//! The PostgreSQL backend, for servers: years of history, and the operator's
//! backups, replication and point-in-time recovery. `storage.url` names the
//! database (`postgres://user:password@host/db`, or `host=… dbname=…`).
//!
//! It only connects: the schema is `schema.rs`'s in PostgreSQL's types, and
//! every statement is `store.rs`'s. Values go to each parameter's own type,
//! which a statement says once prepared (statements are kept per
//! connection). One recorder per database (or schema) for now: a session
//! advisory lock plays the lock file's part, so a second recorder pointed at
//! it runs with its store off. Connections that drop (a server restart) are
//! opened again on the next use. Network connections require verified TLS;
//! Unix sockets and pinned loopback connections may use local plaintext.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};

use postgres::types::{ToSql, Type};
use postgres::config::{Host, SslMode};
use postgres::{Client, Config, GenericClient, NoTls, Statement};
use tokio_postgres_rustls::MakeRustlsConnect;
use tokio_rustls::rustls::crypto::ring;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};

use super::schema::{self, SCHEMA_VERSION};
use super::sql::{Dialect, Exec, Row, V};
use super::store::{Backend, Store};

/// Read connections kept.
const READERS: usize = 2;

/// A connection and the statements prepared on it.
struct Conn {
    client: Client,
    prepared: HashMap<String, Statement>,
}

pub struct PostgresBackend {
    url: String,
    /// The schema it lives in (tests: one each); None: the connection's own.
    schema: Option<String>,
    /// The database, said without its password.
    location: String,
    writer: Mutex<Conn>,
    readers: Mutex<Vec<Conn>>,
}

/// The store in the database `url` names ([`PostgresBackend::open`]).
pub fn open(url: &str) -> Result<Store, String> {
    PostgresBackend::open_in(url, None).map(|b| Store::new(Box::new(b)))
}

/// A fresh store in schema `schema` of `url`'s database, emptied first
/// (tests: each its own).
#[cfg(test)]
pub fn open_fresh_schema(url: &str, schema: &str) -> Result<Store, String> {
    let mut c = connect(url, None)?.client;
    c.batch_execute(&format!("drop schema if exists {schema} cascade; create schema {schema}")).map_err(said)?;
    PostgresBackend::open_in(url, Some(schema.to_string())).map(|b| Store::new(Box::new(b)))
}

impl PostgresBackend {
    /// Connect to the database `url` names (in `schema`), take it for this
    /// recorder, and make its tables if they aren't this build's.
    fn open_in(url: &str, schema: Option<String>) -> Result<PostgresBackend, String> {
        if url.trim().is_empty() {
            return Err("storage.url is empty: say which PostgreSQL database".into());
        }
        let location = redacted(url);
        let mut writer = connect(url, schema.as_deref()).map_err(|e| format!("{location}: {e}"))?;
        take(&mut writer.client).map_err(|e| format!("{location}: {e}"))?;
        prepare(&mut writer.client, &location).map_err(|e| format!("{location}: {e}"))?;
        let readers = (0..READERS).map(|_| connect(url, schema.as_deref())).collect::<Result<Vec<_>, _>>().map_err(|e| format!("{location}: {e}"))?;
        Ok(PostgresBackend { url: url.to_string(), schema, location, writer: Mutex::new(writer), readers: Mutex::new(readers) })
    }
}

impl Backend for PostgresBackend {
    fn kind(&self) -> &'static str {
        "postgres"
    }

    fn location(&self) -> String {
        self.location.clone()
    }

    /// `f` in a transaction on the writer's connection (opened again, and
    /// the database taken again, if the server dropped it).
    fn write(&self, f: &mut dyn FnMut(&mut dyn Exec) -> Result<(), String>) -> Result<(), String> {
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        if w.client.is_closed() {
            log::warn!("Call store: {}: the connection dropped; connecting again", self.location);
            let mut c = connect(&self.url, self.schema.as_deref())?;
            take(&mut c.client)?;
            *w = c;
        }
        let Conn { client, prepared } = &mut *w;
        let mut tx = client.transaction().map_err(|e| format!("could not begin a transaction: {}", said(e)))?;
        f(&mut Pg { c: &mut tx, prepared })?;
        tx.commit().map_err(|e| format!("commit failed: {}", said(e)))
    }

    /// Each table rewritten without its dead rows (`vacuum full` takes each
    /// one's lock while it does: reads of it wait too).
    fn compact(&self) -> Result<(), String> {
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let tables: Vec<&str> = super::schema::TABLES.iter().map(|t| t.name).collect();
        w.client.batch_execute(&format!("vacuum (full, analyze) {}", tables.join(", "))).map_err(|e| format!("vacuum failed: {}", said(e)))
    }

    /// `f` on a read connection from the pool (a new one when all are out,
    /// or the one taken had dropped).
    fn read(&self, f: &mut dyn FnMut(&mut dyn Exec) -> Result<(), String>) -> Result<(), String> {
        let pooled = self.readers.lock().unwrap_or_else(|e| e.into_inner()).pop().filter(|c| !c.client.is_closed());
        let mut c = match pooled {
            Some(c) => c,
            None => connect(&self.url, self.schema.as_deref())?,
        };
        let out = f(&mut Pg { c: &mut c.client, prepared: &mut c.prepared });
        let mut pool = self.readers.lock().unwrap_or_else(|e| e.into_inner());
        if !c.client.is_closed() && pool.len() < READERS {
            pool.push(c);
        }
        out
    }
}

/// Statements on a connection or a transaction of it.
struct Pg<'a, C: GenericClient> {
    c: &'a mut C,
    prepared: &'a mut HashMap<String, Statement>,
}

impl<C: GenericClient> Pg<'_, C> {
    /// `sql` prepared (once per connection), and `ps` as its parameters' types.
    fn statement(&mut self, sql: &str, ps: &[V]) -> Result<(Statement, Vec<Box<dyn ToSql + Sync>>), String> {
        let st = match self.prepared.get(sql) {
            Some(st) => st.clone(),
            None => {
                let st = self.c.prepare(sql).map_err(said)?;
                self.prepared.insert(sql.to_string(), st.clone());
                st
            }
        };
        let args = ps.iter().zip(st.params()).map(|(v, t)| param(v, t)).collect::<Result<Vec<_>, _>>()?;
        Ok((st, args))
    }
}

impl<C: GenericClient> Exec for Pg<'_, C> {
    fn dialect(&self) -> Dialect {
        Dialect::Postgres
    }

    fn execute(&mut self, sql: &str, ps: &[V]) -> Result<u64, String> {
        let (st, args) = self.statement(sql, ps)?;
        let refs: Vec<&(dyn ToSql + Sync)> = args.iter().map(|a| &**a).collect();
        self.c.execute(&st, &refs).map_err(said)
    }

    fn query(&mut self, sql: &str, ps: &[V]) -> Result<Vec<Row>, String> {
        let (st, args) = self.statement(sql, ps)?;
        let refs: Vec<&(dyn ToSql + Sync)> = args.iter().map(|a| &**a).collect();
        Ok(self.c.query(&st, &refs).map_err(said)?.iter().map(row).collect())
    }

    fn batch(&mut self, sql: &str) -> Result<(), String> {
        self.c.batch_execute(sql).map_err(said)
    }
}

/// `v` as a parameter of type `t`.
fn param(v: &V, t: &Type) -> Result<Box<dyn ToSql + Sync>, String> {
    let bad = || format!("{v:?} can't be a {t}");
    Ok(match v {
        V::Null => match *t {
            Type::INT2 => Box::new(None::<i16>),
            Type::INT4 => Box::new(None::<i32>),
            Type::INT8 => Box::new(None::<i64>),
            Type::FLOAT4 => Box::new(None::<f32>),
            Type::FLOAT8 => Box::new(None::<f64>),
            Type::BOOL => Box::new(None::<bool>),
            Type::JSON | Type::JSONB => Box::new(None::<serde_json::Value>),
            _ => Box::new(None::<String>),
        },
        V::Int(i) => match *t {
            Type::INT2 => Box::new(i16::try_from(*i).map_err(|_| bad())?),
            Type::INT4 => Box::new(i32::try_from(*i).map_err(|_| bad())?),
            Type::INT8 => Box::new(*i),
            Type::FLOAT4 => Box::new(*i as f32),
            Type::FLOAT8 => Box::new(*i as f64),
            Type::BOOL => Box::new(*i != 0),
            Type::TEXT | Type::VARCHAR => Box::new(i.to_string()),
            _ => return Err(bad()),
        },
        V::Real(r) => match *t {
            Type::FLOAT4 => Box::new(*r as f32),
            Type::FLOAT8 => Box::new(*r),
            Type::INT8 => Box::new(*r as i64),
            _ => return Err(bad()),
        },
        V::Bool(b) => match *t {
            Type::BOOL => Box::new(*b),
            Type::INT2 => Box::new(i16::from(*b)),
            Type::INT4 => Box::new(i32::from(*b)),
            Type::INT8 => Box::new(i64::from(*b)),
            _ => return Err(bad()),
        },
        V::Text(s) => match *t {
            Type::JSON | Type::JSONB => Box::new(serde_json::from_str::<serde_json::Value>(s).map_err(|e| format!("not JSON: {e}"))?),
            _ => Box::new(s.clone()),
        },
    })
}

/// A row's values, by each column's type (JSON as its text).
fn row(r: &postgres::Row) -> Row {
    Row(r
        .columns()
        .iter()
        .enumerate()
        .map(|(i, c)| match *c.type_() {
            Type::INT2 => r.get::<_, Option<i16>>(i).map_or(V::Null, |v| V::Int(v.into())),
            Type::INT4 => r.get::<_, Option<i32>>(i).map_or(V::Null, |v| V::Int(v.into())),
            Type::INT8 => r.get::<_, Option<i64>>(i).map_or(V::Null, V::Int),
            Type::FLOAT4 => r.get::<_, Option<f32>>(i).map_or(V::Null, |v| V::Real(v.into())),
            Type::FLOAT8 => r.get::<_, Option<f64>>(i).map_or(V::Null, V::Real),
            Type::BOOL => r.get::<_, Option<bool>>(i).map_or(V::Null, V::Bool),
            Type::JSON | Type::JSONB => r.get::<_, Option<serde_json::Value>>(i).map_or(V::Null, |v| V::Text(v.to_string())),
            _ => r.get::<_, Option<String>>(i).map_or(V::Null, V::Text),
        })
        .collect())
}

/// The chosen transport is recomputed for every connection, including pool
/// expansion and reconnects; no path can silently fall back from TLS.
fn connect(url: &str, schema: Option<&str>) -> Result<Conn, String> {
    let mut client = connect_client(url)?;
    if let Some(s) = schema {
        client.batch_execute(&format!("set search_path to {s}")).map_err(said)?;
    }
    Ok(Conn { client, prepared: HashMap::new() })
}

/// Also used by the schema parity test, so it follows the production transport policy.
pub(super) fn connect_client(url: &str) -> Result<Client, String> {
    let (config, transport) = connection_config(url)?;
    match transport {
        Transport::Local => config.connect(NoTls).map_err(said),
        Transport::VerifiedTls => config.connect(tls_connector()?).map_err(said),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Transport {
    Local,
    VerifiedTls,
}

fn connection_config(url: &str) -> Result<(Config, Transport), String> {
    // The driver's default is sslmode=prefer, which permits a plaintext
    // fallback. Pin the one conventional localhost name to loopback so a
    // changed resolver cannot turn this local exception into remote plaintext.
    let mut config: Config = url.parse().map_err(|_| "invalid PostgreSQL storage.url".to_string())?;
    if config.get_hosts() == [Host::Tcp("localhost".to_string())] && config.get_hostaddrs().is_empty() {
        config.hostaddr(IpAddr::V4(Ipv4Addr::LOCALHOST));
    }
    let local = match config.get_hostaddrs() {
        [] => !config.get_hosts().is_empty() && config.get_hosts().iter().all(|h| match h {
            Host::Tcp(name) => name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()),
            #[cfg(unix)]
            Host::Unix(_) => true,
        }),
        addrs => (config.get_hosts().is_empty() || addrs.len() == config.get_hosts().len())
            && addrs.iter().all(IpAddr::is_loopback),
    };
    if local && config.get_ssl_mode() != SslMode::Require {
        config.ssl_mode(SslMode::Disable);
        return Ok((config, Transport::Local));
    }
    if !local && config.get_ssl_mode() == SslMode::Disable {
        return Err("remote PostgreSQL requires verified TLS; remove sslmode=disable (or use a Unix socket or loopback tunnel)".into());
    }
    config.ssl_mode(SslMode::Require);
    Ok((config, Transport::VerifiedTls))
}

fn tls_connector() -> Result<MakeRustlsConnect, String> {
    let native = rustls_native_certs::load_native_certs();
    let mut roots = RootCertStore::empty();
    let (accepted, _) = roots.add_parsable_certificates(native.certs);
    if accepted == 0 {
        return Err("PostgreSQL TLS has no usable system CA certificates; install the database CA or set SSL_CERT_FILE".into());
    }
    tls_connector_with_roots(roots)
}

fn tls_connector_with_roots(roots: RootCertStore) -> Result<MakeRustlsConnect, String> {
    let tls = ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
        .with_safe_default_protocol_versions().map_err(|e| format!("PostgreSQL TLS setup: {e}"))?
        .with_root_certificates(roots).with_no_client_auth();
    Ok(MakeRustlsConnect::new(tls))
}

/// Take the database (its schema) for this recorder: a session advisory
/// lock, let go when the connection closes.
fn take(c: &mut Client) -> Result<(), String> {
    let got: bool = c.query_one("select pg_try_advisory_lock(hashtext('trunk-pro:' || current_schema()))", &[]).map_err(said)?.get(0);
    if got { Ok(()) } else { Err("another Trunk Recorder Pro is using this database".into()) }
}

/// The tables at this build's schema, in one transaction: kept if they are,
/// otherwise (nothing migrated while in development) dropped and made afresh.
fn prepare(c: &mut Client, location: &str) -> Result<(), String> {
    let mut tx = c.transaction().map_err(said)?;
    tx.batch_execute("create table if not exists schema_version (version integer not null)").map_err(said)?;
    let have: Option<i32> = tx.query_opt("select version from schema_version", &[]).map_err(said)?.map(|r| r.get(0));
    let want = SCHEMA_VERSION as i32;
    if have == Some(want) {
        return tx.commit().map_err(said);
    }
    // (One that only lacks what this version adds is brought up to it: schema::upgrade.)
    if let Some(sql) = have.and_then(|v| schema::upgrade(Dialect::Postgres, v as u32)) {
        tx.batch_execute(&sql).map_err(said)?;
        tx.execute("update schema_version set version = $1", &[&want]).map_err(said)?;
        log::info!("Call store: {location} upgraded from schema version {} to {want}", have.unwrap_or_default());
        return tx.commit().map_err(said);
    }
    if let Some(v) = have {
        log::warn!("Call store: {location} has schema version {v}, not this build's {want}; its tables are made afresh");
    }
    tx.batch_execute(&format!("drop table if exists {} cascade", schema::tables_to_drop())).map_err(said)?;
    tx.batch_execute(&schema::ddl(Dialect::Postgres)).map_err(said)?;
    tx.execute("delete from schema_version", &[]).map_err(said)?;
    tx.execute("insert into schema_version (version) values ($1)", &[&want]).map_err(said)?;
    tx.commit().map_err(said)
}

/// What went wrong, as the server said it (the driver's own words for a
/// server's error are just "db error").
fn said(e: postgres::Error) -> String {
    match e.as_db_error() {
        Some(d) => format!("{} ({})", d.message(), d.code().code()),
        None => e.to_string(),
    }
}

/// A location made only from parsed, non-secret connection fields. The raw
/// string can carry a password in URI userinfo, query parameters or quoted
/// key-value syntax, so removing `password=` text is insufficient.
fn redacted(url: &str) -> String {
    let Ok(config) = url.parse::<Config>() else { return "PostgreSQL (invalid storage.url)".into() };
    let hosts = config.get_hosts().iter().enumerate().map(|(i, host)| {
        let name = match host {
            Host::Tcp(name) if name.contains(':') => format!("[{name}]"),
            Host::Tcp(name) => name.clone(),
            #[cfg(unix)]
            Host::Unix(path) => path.display().to_string(),
        };
        let port = match config.get_ports() {
            [] => None,
            [port] => Some(*port),
            ports => ports.get(i).copied(),
        };
        port.map_or(name.clone(), |port| format!("{name}:{port}"))
    }).collect::<Vec<_>>().join(",");
    let hosts = if hosts.is_empty() { "default host" } else { &hosts };
    format!("PostgreSQL {hosts} / {}", config.get_dbname().unwrap_or("default database"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_hosts_require_verified_tls_and_local_sockets_stay_local() {
        let (remote, transport) = connection_config("host=db.example user=trp password=synthetic").unwrap();
        assert_eq!(transport, Transport::VerifiedTls);
        assert_eq!(remote.get_ssl_mode(), SslMode::Require);
        let (remote, transport) = connection_config("host=127.0.0.1 hostaddr=192.0.2.1 user=trp").unwrap();
        assert_eq!(transport, Transport::VerifiedTls, "the actual address, not its label, controls the exception");
        assert_eq!(remote.get_ssl_mode(), SslMode::Require);
        assert!(connection_config("host=db.example sslmode=disable password=synthetic").unwrap_err().contains("requires verified TLS"));
        let (local, transport) = connection_config("host=localhost user=trp").unwrap();
        assert_eq!(transport, Transport::Local);
        assert_eq!(local.get_hostaddrs(), &[IpAddr::V4(Ipv4Addr::LOCALHOST)], "localhost must be pinned, not resolved again");
        let (_, transport) = connection_config("host=db.example hostaddr=127.0.0.1 user=trp").unwrap();
        assert_eq!(transport, Transport::Local, "a pinned loopback tunnel remains usable");
        assert_eq!(connection_config("hostaddr=127.0.0.1 user=trp").unwrap().1, Transport::Local);
        let (_, transport) = connection_config("host=127.0.0.1 sslmode=require user=trp").unwrap();
        assert_eq!(transport, Transport::VerifiedTls);
        #[cfg(unix)]
        assert_eq!(connection_config("host=/var/run/postgresql user=trp").unwrap().1, Transport::Local);
    }

    #[test]
    fn refused_tls_never_sends_a_startup_or_password() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(3);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
                    Err(e) => panic!("TLS test server did not receive a connection: {e}"),
                }
            };
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut request = [0; 8];
            stream.read_exact(&mut request).unwrap();
            assert_eq!(request, [0, 0, 0, 8, 4, 210, 22, 47], "the first bytes must be PostgreSQL's SSLRequest");
            stream.write_all(b"N").unwrap();
            let mut after = [0; 64];
            assert_eq!(stream.read(&mut after).unwrap(), 0, "TLS refusal must close before the startup message");
        });
        let error = connect(&format!("host=127.0.0.1 port={port} user=trp password=synthetic sslmode=require"), None).err().expect("TLS refusal");
        assert!(!error.contains("synthetic"), "the error must not reveal the password");
        server.join().unwrap();
    }

    #[test]
    fn a_loopback_hostaddr_stays_usable_without_tls() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::Duration;

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut length = [0; 4];
            stream.read_exact(&mut length).unwrap();
            let len = u32::from_be_bytes(length) as usize;
            assert!((8..2048).contains(&len), "a plaintext StartupMessage must arrive directly");
            let mut startup = vec![0; len - 4];
            stream.read_exact(&mut startup).unwrap();
            assert_eq!(&startup[..4], &[0, 3, 0, 0]);
            stream.write_all(b"R\0\0\0\x08\0\0\0\0Z\0\0\0\x05I").unwrap();
        });
        let client = connect_client(&format!("hostaddr=127.0.0.1 port={port} user=trp")).unwrap();
        drop(client);
        server.join().unwrap();
    }

    #[test]
    fn tls_accepts_only_a_trusted_server_with_the_expected_name() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::Duration;

        use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair, KeyUsagePurpose};
        use tokio_rustls::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
        use tokio_rustls::rustls::{ServerConfig, ServerConnection, StreamOwned};

        let ca_key = KeyPair::generate().unwrap();
        let mut ca_params = CertificateParams::new(vec!["test CA".to_string()]).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let leaf_key = KeyPair::generate().unwrap();
        let leaf = CertificateParams::new(vec!["db.example".to_string()]).unwrap().signed_by(&leaf_key, &Issuer::from_params(&ca_params, &ca_key)).unwrap();
        let server_config = Arc::new(ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
            .with_safe_default_protocol_versions().unwrap().with_no_client_auth()
            .with_single_cert(vec![leaf.der().clone(), ca.der().clone()], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der()))).unwrap());

        for (hostname, trust_ca, expect_startup) in [
            ("db.example", true, true),
            ("wrong.example", true, false),
            ("db.example", false, false),
        ] {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let server_config = server_config.clone();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                stream.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut request = [0; 8];
                stream.read_exact(&mut request).unwrap();
                assert_eq!(request, [0, 0, 0, 8, 4, 210, 22, 47]);
                stream.write_all(b"S").unwrap();
                let mut tls = StreamOwned::new(ServerConnection::new(server_config).unwrap(), stream);
                let mut length = [0; 4];
                if tls.read_exact(&mut length).is_err() { return false }
                let mut startup = vec![0; u32::from_be_bytes(length) as usize - 4];
                tls.read_exact(&mut startup).unwrap();
                tls.write_all(b"R\0\0\0\x08\0\0\0\0Z\0\0\0\x05I").unwrap();
                tls.flush().unwrap();
                true
            });

            let mut roots = RootCertStore::empty();
            if trust_ca { roots.add(ca.der().clone()).unwrap(); }
            let (config, transport) = connection_config(&format!("host={hostname} hostaddr=127.0.0.1 port={port} user=trp sslmode=require")).unwrap();
            assert_eq!(transport, Transport::VerifiedTls);
            let result = config.connect(tls_connector_with_roots(roots).unwrap());
            assert_eq!(result.is_ok(), expect_startup, "TLS result for {hostname}, trusted CA: {trust_ca}");
            assert_eq!(server.join().unwrap(), expect_startup, "server should see startup only after a verified TLS handshake");
        }
    }

    #[test]
    fn a_url_is_said_without_its_password() {
        assert_eq!(redacted("postgres://trp:secret@db.example:5432/trunk"), "PostgreSQL db.example:5432 / trunk");
        assert_eq!(redacted("postgresql://db/trunk"), "PostgreSQL db:5432 / trunk");
        assert_eq!(redacted("host=db user=trp password=secret dbname=trunk"), "PostgreSQL db / trunk");
        assert_eq!(redacted("postgres://db/trunk?password=query-secret"), "PostgreSQL db:5432 / trunk");
        assert_eq!(redacted("host=db user=trp password='quoted secret' dbname=trunk"), "PostgreSQL db / trunk");
        assert_eq!(redacted("postgres://trp:secret@[bad/trunk"), "PostgreSQL (invalid storage.url)");
    }

    /// The database is this recorder's: a second store on it is refused;
    /// another version's tables are made afresh. (With `TRP_PG_URL`.)
    #[test]
    fn a_second_recorder_is_refused_and_another_version_made_afresh() {
        let Ok(url) = std::env::var("TRP_PG_URL") else { return };
        let first = open_fresh_schema(&url, "t_pg_lock").unwrap();
        let err = PostgresBackend::open_in(&url, Some("t_pg_lock".into())).err().expect("refused");
        assert!(err.contains("another Trunk Recorder Pro"), "{err}");
        first.apply(vec![crate::db::Change::Meta { key: "a".into(), value: "1".into() }]).unwrap();
        first.batch_for_test("update schema_version set version = 99");
        drop(first);
        let again = Store::new(Box::new(PostgresBackend::open_in(&url, Some("t_pg_lock".into())).unwrap()));
        assert_eq!(again.scalar("select max(version)::bigint from schema_version"), i64::from(SCHEMA_VERSION));
        assert_eq!(again.scalar("select count(*) from meta"), 0, "made afresh");
    }

    /// A version 8 store (v0.3.0's) is upgraded in place, its rows kept. (With `TRP_PG_URL`.)
    #[test]
    fn a_version_8_store_is_upgraded_in_place() {
        let Ok(url) = std::env::var("TRP_PG_URL") else { return };
        let first = open_fresh_schema(&url, "t_pg_v8").unwrap();
        first.batch_for_test("insert into systems (id, short_name, kind) values (1, 'a', 'p25');
            insert into talkgroups (system_id, number, alpha_tag, mode, description, tag, category, priority, preferred_nac, preferred_site, ignore, sort_order, comment, origin, origin_name, origin_at)
              values (1, 101, 'Fire', 'D', '', '', '', 1, 0, '', false, 0, '', 'file', 'x.csv', 5);
            drop table call_products; drop table unit_names; alter table talkgroups drop column origin, drop column origin_name, drop column origin_at;
            update schema_version set version = 8");
        drop(first);
        let again = Store::new(Box::new(PostgresBackend::open_in(&url, Some("t_pg_v8".into())).unwrap()));
        assert_eq!(again.scalar("select max(version)::bigint from schema_version"), i64::from(SCHEMA_VERSION));
        assert_eq!(again.talkgroups(1).unwrap().iter().map(|r| (r.tg.alpha_tag.as_str(), r.origin.is_none())).collect::<Vec<_>>(), [("Fire", true)]);
        assert!(again.unit_names(1).unwrap().is_empty());
    }
}
