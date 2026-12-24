//! A system's sites as somewhere else lists them (RadioReference, a directory, a sites file): which of yours each is
//! ([`sites_listed`]), for the import dialog too, and taking the names they have there ([`Config::name_sites`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use trunk_core::trunk::{IdField, Identity, Origin, SiteId, SystemId};
use trunk_recorder_plugin::SiteIdentity;

use crate::config::{Config, System, SystemKind};
use crate::radioreference::{RrSite, SiteNamed};

/// Two frequencies written for one channel are this near, Hz.
const SAME_CHANNEL_HZ: f64 = 100.0;

/// A site as somewhere else lists it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ListedSite {
    /// The directory's ID for it ("": none).
    pub directory_id: String,
    /// What it says of itself on the air, as the list has it.
    pub expect: SiteIdentity,
    /// The control channels the list marks (empty: it marks none).
    pub control_channels_hz: Vec<f64>,
    /// Its other frequencies: voice channels, or, with no control channel marked, any of which may be it.
    pub unmarked_hz: Vec<f64>,
}

/// Which of `sys`'s sites (by place) each of `listed`, a list of that system's sites, is: none, one you don't have. In
/// this order, each of yours being one listed at most:
///
/// 1. the directory's record of it;
/// 2. its address ([`Identity::same_site`]), as you expect it or as `heard` on the air. The list's NAC isn't held
///    against it: within a system the address says which site it is, and a list's NAC may be an old one;
/// 3. a control channel that only one of the sites listed has, unless both have an address and they aren't the same: a
///    system uses a frequency again at sites far apart. Its voice channels say nothing;
/// 4. where the list marks no control channel of it, its frequencies, among all of yours (control, watched or voice):
///    one that only it has, unless another of your frequencies is another listed site's alone. The same of addresses.
pub fn sites_listed(sys: &System, heard: &BTreeMap<SiteId, SiteIdentity>, listed: &[ListedSite]) -> Vec<Option<usize>> {
    let mine: Vec<Vec<Identity>> = sys.sites.iter().map(|s| [Some(&s.expect), heard.get(&s.id)].into_iter().flatten().map(Identity::of_site).filter(|id| id.site().is_some()).collect()).collect();
    let theirs: Vec<Identity> = listed.iter().map(|l| Identity::of_site(&SiteIdentity { nac: None, ..l.expect })).collect();
    let has = |list: &[f64], hz: f64| list.iter().any(|&f| (f - hz).abs() < SAME_CHANNEL_HZ);
    let by_address = |i: usize, k: usize| mine[i].iter().any(|id| id.same_site(&theirs[k]));
    let another = |i: usize, k: usize| !mine[i].is_empty() && theirs[k].site().is_some() && !by_address(i, k);
    // The one site listed with a frequency, as a control channel or as any.
    let only = |hz: f64, any: bool| {
        let mut with = (0..listed.len()).filter(|&k| has(&listed[k].control_channels_hz, hz) || any && has(&listed[k].unmarked_hz, hz));
        with.next().filter(|_| with.next().is_none())
    };
    let rules: [&dyn Fn(usize, usize) -> bool; 4] = [
        &|i, k| !listed[k].directory_id.is_empty() && listed[k].directory_id == sys.sites[i].directory_id,
        &by_address,
        &|i, k| !another(i, k) && sys.sites[i].control_channels_hz.iter().any(|&f| only(f, false) == Some(k)),
        &|i, k| {
            let s = &sys.sites[i];
            let mut told = s.followed_hz(sys).into_iter().chain(s.voice_hz(sys)).filter_map(|f| only(f, true)).peekable();
            listed[k].control_channels_hz.is_empty() && !another(i, k) && told.peek().is_some() && told.all(|x| x == k)
        },
    ];
    let mut out: Vec<Option<usize>> = vec![None; listed.len()];
    for rule in rules {
        for k in 0..listed.len() {
            if out[k].is_none() {
                out[k] = (0..sys.sites.len()).find(|&i| !out.contains(&Some(i)) && rule(i, k));
            }
        }
    }
    out
}

/// Where a site heard on the air (`site`: what it says of itself, and its control channels) belongs among `systems`,
/// those of its `kind`: the system and the site by place, or a system with no such site yet. None: a system you don't
/// have. `heard`: what the running sites say of themselves.
///
/// Its system is the one whose network it says (P25: WACN and System ID; SmartNet and NXDN: System ID; TETRA: MCC and
/// network); else one that nothing it says is against, that has the
/// site: by its System ID and address, or a control channel ([`sites_listed`]).
pub fn home_of(systems: &[System], heard: &BTreeMap<SiteId, SiteIdentity>, kind: SystemKind, site: &ListedSite) -> Option<(usize, Option<usize>)> {
    let network: Vec<IdField> = kind.info().site_lock().filter(|f| matches!(f, IdField::Wacn | IdField::SysId | IdField::Mcc | IdField::Network)).collect();
    let its = Identity::of_site(&site.expect);
    let of_kind = || systems.iter().enumerate().filter(|(_, s)| s.kind == kind);
    let said = |s: &System| -> Vec<Identity> { s.sites.iter().flat_map(|x| [Some(&x.expect), heard.get(&x.id)]).flatten().map(Identity::of_site).collect() };
    let agrees = |id: &Identity, f: IdField| its.get(f).is_some() && its.get(f) == id.get(f);
    let which = |s: &System| sites_listed(s, heard, std::slice::from_ref(site))[0];
    if let Some((k, s)) = of_kind().find(|(_, s)| !network.is_empty() && said(s).iter().any(|id| network.iter().all(|&f| agrees(id, f)))) {
        return Some((k, which(s)));
    }
    of_kind().find_map(|(k, s)| {
        let ids = said(s);
        let shares = s.sites.iter().flat_map(|x| &x.control_channels_hz).any(|f| site.control_channels_hz.iter().any(|g| (f - g).abs() < SAME_CHANNEL_HZ));
        let may_be = ids.iter().all(|id| its.conflict(id, &network).is_none()) && (shares || ids.iter().any(|id| agrees(id, IdField::SysId) || agrees(id, IdField::Network)));
        may_be.then(|| which(s)).flatten().map(|i| (k, Some(i)))
    })
}

impl Config {
    /// Name system `system`'s sites as RadioReference does (`listed`: its sites there; `from`: it), each found by
    /// [`sites_listed`] (`heard`: what each says of itself on the air): those it may name ([`System::may_name_site`]),
    /// by a name none else has ([`Config::free_site_name`]). The sites named, or renamed; its preferred site follows.
    pub fn name_sites(&mut self, system: SystemId, heard: &BTreeMap<SiteId, SiteIdentity>, listed: &[RrSite], from: &Origin) -> Vec<SiteNamed> {
        let Some(s) = self.systems.iter().position(|s| s.id == system) else { return vec![] };
        let kind = self.systems[s].kind;
        let which = sites_listed(&self.systems[s], heard, &listed.iter().map(|l| l.listed(kind)).collect::<Vec<_>>());
        let mut named = Vec::new();
        for i in 0..self.systems[s].sites.len() {
            let sys = &self.systems[s];
            let Some(theirs) = which.iter().position(|w| *w == Some(i)).map(|k| &listed[k]) else { continue };
            if !sys.may_name_site(&sys.sites[i], from.kind) {
                continue;
            }
            let (was, name) = (sys.site_name(&sys.sites[i]).to_string(), self.free_site_name(sys, Some(i), &theirs.name, " "));
            if name.is_empty() || name == was {
                continue;
            }
            let sys = &mut self.systems[s];
            if sys.preferred_site.eq_ignore_ascii_case(&was) {
                sys.preferred_site = name.clone();
            }
            let site = &mut sys.sites[i];
            (site.name, site.name_origin) = (name.clone(), Some(from.clone()));
            named.push(SiteNamed { site: site.id, was, name });
        }
        named
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Site;
    use crate::radioreference::RrFreq;
    use serde_json::json;
    use trunk_core::trunk::OriginKind;

    fn config(sites: serde_json::Value) -> Config {
        Config::from_json(&json!({ "systems": [{ "shortName": "dcfd", "type": "p25", "sites": sites }, { "shortName": "town" }], "conventional": [{ "shortName": "fd" }] }).to_string()).unwrap()
    }

    fn id(rfss: u32, site: u32) -> SiteIdentity {
        SiteIdentity { rfss: Some(rfss), site: Some(site), ..Default::default() }
    }

    fn rr() -> Origin {
        Origin { kind: OriginKind::RadioReference, name: "RadioReference system 1".into(), at: 9 }
    }

    /// Which of yours a site listed elsewhere is: every way they can be alike or not.
    #[test]
    fn which_of_your_sites_a_list_means() {
        let sys = |expect: SiteIdentity, ccs: &[f64]| System { sites: vec![Site { id: SiteId(4), directory_id: "site_a".into(), expect, control_channels_hz: ccs.to_vec(), ..Default::default() }], ..Default::default() };
        let l = |expect: SiteIdentity, ccs: &[f64]| ListedSite { expect, control_channels_hz: ccs.to_vec(), ..Default::default() };
        let heard = |x: SiteIdentity| BTreeMap::from([(SiteId(4), x)]);
        let none = BTreeMap::new();
        let is = |s: &System, h: &BTreeMap<_, _>, l: ListedSite| sites_listed(s, h, &[l]) == [Some(0)];
        let any = SiteIdentity::default;
        assert!(is(&sys(id(1, 3), &[]), &none, l(id(1, 3), &[])), "the address you expect");
        assert!(is(&sys(any(), &[]), &heard(id(1, 3)), l(id(1, 3), &[])), "the address heard");
        assert!(is(&sys(SiteIdentity { rfss: None, ..id(0, 3) }, &[]), &none, l(id(1, 3), &[])), "an RFSS not known");
        assert!(is(&sys(SiteIdentity { nac: Some(0x443), ..id(1, 3) }, &[]), &none, l(SiteIdentity { nac: Some(0x1), ..id(1, 3) }, &[])), "the list's old NAC");
        assert!(!is(&sys(id(2, 3), &[]), &none, l(id(1, 3), &[])), "another RFSS's site 3");
        assert!(is(&sys(any(), &[851e6]), &none, l(id(1, 3), &[851_000_050.0])), "a control channel, no address of yours known");
        assert!(!is(&sys(id(1, 7), &[851e6]), &none, l(id(1, 3), &[851e6])), "the same channel at another site");
        assert!(!is(&sys(any(), &[851e6]), &heard(id(1, 7)), l(id(1, 3), &[851e6])), "another site is heard there");
        assert!(!is(&sys(any(), &[851e6]), &none, l(id(1, 3), &[])), "nothing of it is yours");
        // The list marks a control channel: its others are voice channels, and one says nothing, even of your control
        // channel. It marks none: any of them may be it, among any of yours, whichever list a kind keeps them in.
        let voice = |ccs: &[f64], others: &[f64]| ListedSite { unmarked_hz: others.to_vec(), ..l(any(), ccs) };
        assert!(!is(&sys(any(), &[851e6]), &none, voice(&[852e6], &[851e6])), "a voice channel there is your control channel");
        let of = |kind: &str, site: serde_json::Value| -> System { serde_json::from_value(json!({ "type": kind, "sites": [site] })).unwrap() };
        for (kind, site) in [
            ("smartnet", json!({ "controlChannelsHz": [851e6] })), ("smartnet", json!({ "voiceChannelsHz": [851e6] })),
            ("dmr", json!({ "dmrChannelsHz": [851e6] })), ("dmr", json!({ "lcnTableHz": { "3": 851e6 } })), ("nxdn", json!({ "nxdnChannelsHz": [851e6] })),
            ("edacs", json!({ "lcnTableHz": { "1": 851e6 } })), ("ltr", json!({ "lcnTableHz": { "1": 851e6 } })), ("tetra", json!({ "controlChannelsHz": [851e6] })),
        ] {
            let s = of(kind, site.clone());
            assert!(is(&s, &none, voice(&[], &[850e6, 851e6])), "{kind} {site}: none marked");
            assert!(!is(&s, &none, voice(&[], &[850e6])), "{kind} {site}: none of yours");
            assert!(!is(&s, &none, voice(&[850e6], &[851e6])), "{kind} {site}: marked, and it isn't yours");
        }
        let own = sys(any(), &[851e6, 852e6]);
        let listed = |x: &[ListedSite]| sites_listed(&own, &none, x);
        assert_eq!(listed(&[voice(&[], &[851e6, 853e6]), voice(&[], &[851e6])]), [None, None], "two of them have it");
        assert_eq!(listed(&[voice(&[], &[851e6]), voice(&[], &[852e6])]), [None, None], "one of yours in each");
        assert_eq!(listed(&[voice(&[], &[851e6]), voice(&[852e6], &[])]), [None, Some(0)], "a control channel marked tells first");
        assert!(!is(&sys(id(1, 7), &[851e6]), &none, ListedSite { expect: id(1, 3), ..voice(&[], &[851e6]) }), "another site by its address");
        assert!(is(&sys(id(1, 7), &[]), &none, ListedSite { directory_id: "site_a".into(), ..l(id(1, 3), &[]) }), "the directory's record of it");
        // A frequency two of the sites listed have tells neither; one that only one has does.
        let two = [l(any(), &[851e6, 852e6]), l(any(), &[851e6, 853e6])];
        assert_eq!(sites_listed(&sys(any(), &[851e6]), &none, &two), [None, None]);
        assert_eq!(sites_listed(&sys(any(), &[851e6, 853e6]), &none, &two), [None, Some(0)]);
        // Each of yours is one of them at most, and its address decides, wherever it is in the list.
        assert_eq!(sites_listed(&sys(id(1, 3), &[851e6]), &none, &[l(any(), &[851e6]), l(id(1, 3), &[])]), [None, Some(0)]);
    }

    /// Whose a site heard is: by its network, its address or a control channel, as set or as heard.
    #[test]
    fn where_a_site_heard_belongs() {
        let full = |rfss, site| SiteIdentity { wacn: Some(0xbee00), sys_id: Some(0x954), nac: Some(0x443), ..id(rfss, site) };
        let sys = |kind: &str, expect: SiteIdentity, ccs: &[f64]| -> System { serde_json::from_value(json!({ "type": kind, "sites": [{ "id": 4, "expect": expect, "controlChannelsHz": ccs }] })).unwrap() };
        let l = |expect: SiteIdentity, ccs: &[f64]| ListedSite { expect, control_channels_hz: ccs.to_vec(), ..Default::default() };
        let none = BTreeMap::new();
        let p25 = |s: &[System], h: &BTreeMap<_, _>, l: ListedSite| home_of(s, h, SystemKind::P25, &l);
        let any = SiteIdentity::default;
        let locked = [sys("p25", any(), &[770e6]), sys("p25", full(1, 1), &[857e6])];
        assert_eq!(p25(&locked, &none, l(full(1, 1), &[858e6])), Some((1, Some(0))), "another control channel of it");
        assert_eq!(p25(&locked, &none, l(full(1, 2), &[858e6])), Some((1, None)), "another site of its system");
        assert_eq!(p25(&locked, &none, l(SiteIdentity { sys_id: Some(0x3cf), ..full(1, 1) }, &[858e6])), None, "another system's site 1-1");
        assert_eq!(p25(&locked, &none, l(SiteIdentity { sys_id: Some(0x3cf), ..full(1, 1) }, &[857e6])), None, "another system on its channel");
        assert_eq!(p25(&locked, &none, l(SiteIdentity { wacn: None, ..full(1, 1) }, &[858e6])), Some((1, Some(0))), "its WACN not heard yet");
        assert_eq!(p25(&locked, &none, l(SiteIdentity { wacn: None, ..full(1, 2) }, &[858e6])), None, "nor known to be of it");
        assert_eq!(p25(&locked, &none, l(any(), &[857e6])), Some((1, Some(0))), "its control channel, saying nothing yet");
        assert_eq!(p25(&[sys("p25", id(1, 1), &[857e6])], &none, l(full(1, 1), &[858e6])), None, "a site number alone is any system's");
        let unlocked = [sys("p25", any(), &[857e6])];
        assert_eq!(p25(&unlocked, &none, l(full(1, 1), &[858e6])), None);
        assert_eq!(p25(&unlocked, &BTreeMap::from([(SiteId(4), full(1, 1))]), l(full(1, 1), &[858e6])), Some((0, Some(0))), "no site lock: as heard");
        assert_eq!(p25(&[sys("smartnet", any(), &[857e6])], &none, l(any(), &[857e6])), None, "another kind's");
        // A kind with no WACN: its System ID is its network.
        let of = |sys_id, site| SiteIdentity { sys_id: Some(sys_id), site, ..Default::default() };
        for (name, kind) in [("smartnet", SystemKind::Smartnet), ("nxdn", SystemKind::Nxdn)] {
            let s = [sys(name, of(0x2d1b, Some(3)), &[857e6])];
            let at = |id| home_of(&s, &none, kind, &l(id, &[858e6]));
            assert_eq!(at(of(0x2d1b, Some(3))), Some((0, Some(0))), "{name}: its site");
            assert_eq!(at(of(0x2d1b, Some(4))), Some((0, None)), "{name}: another site of it");
            assert_eq!(at(of(0x2d1b, None)), Some((0, None)), "{name}: a site not said");
            assert_eq!(at(of(0x2d1c, Some(3))), None, "{name}: another system");
        }
        assert_eq!(home_of(&[sys("edacs", id(1, 3), &[857e6])], &none, SystemKind::Edacs, &l(id(1, 3), &[858e6])), None, "EDACS says no network");
    }

    /// RadioReference names the sites that have no name, and renames those it named; never one you named (typed, or of
    /// no known origin), nor one another source did.
    #[test]
    fn sites_named_as_radioreference_names_them_unless_you_did() {
        let by = |kind: &str| json!({ "kind": kind, "at": 1 });
        let mut c = config(json!([
            { "name": "dcfd", "controlChannelsHz": [857_987_500.0] },
            { "name": "Mine", "controlChannelsHz": [858_987_500.0] },
            { "name": "dcfd-1-3", "expect": { "rfss": 1, "site": 3 } },
            { "name": "Old Name", "nameOrigin": by("radioReference"), "controlChannelsHz": [860_987_500.0] },
            { "name": "dcfd-2", "controlChannelsHz": [861_987_500.0] },
            { "name": "Typed", "nameOrigin": by("edited"), "controlChannelsHz": [862_987_500.0] },
            { "name": "Directory's", "nameOrigin": by("directory"), "controlChannelsHz": [863_987_500.0] },
            { "name": "dcfd-9", "nameOrigin": by("edited"), "controlChannelsHz": [864_987_500.0] },
            { "name": "dcfd-10", "controlChannelsHz": [865_987_500.0] },
            { "name": "dcfd-11" },
        ]));
        c.systems[0].preferred_site = "old name".into();
        let site = |name: &str, site: u16, hz: u64| RrSite { rfss: Some(1), site: Some(site), name: name.into(), freqs: vec![RrFreq { hz, control: true, ..Default::default() }], ..Default::default() };
        let mut voice = site("Voice", 10, 1);
        voice.freqs.push(RrFreq { hz: 865_987_500, ..Default::default() });
        let listed = [
            site("North / Simulcast", 1, 857_987_500), site("Theirs", 2, 858_987_500), site("East", 3, 1), site("New Name", 4, 860_987_500), site("East", 5, 861_987_500),
            site("Theirs", 6, 862_987_500), site("Theirs", 7, 863_987_500), site("Theirs", 8, 864_987_500), voice, site("town", 11, 2),
        ];
        let heard = BTreeMap::from([(c.systems[0].sites[9].id, id(1, 11))]);
        let named = c.name_sites(c.systems[0].id, &heard, &listed, &rr());
        assert_eq!(named.iter().map(|n| (n.site, n.was.as_str(), n.name.as_str())).collect::<Vec<_>>(), [
            (c.systems[0].sites[0].id, "dcfd", "North - Simulcast"),
            (c.systems[0].sites[2].id, "dcfd-1-3", "East"),
            (c.systems[0].sites[3].id, "Old Name", "New Name"),
            (c.systems[0].sites[4].id, "dcfd-2", "East 2"),
            (c.systems[0].sites[9].id, "dcfd-11", "town 2"),
        ]);
        let sys = &c.systems[0];
        assert_eq!(sys.sites.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["North - Simulcast", "Mine", "East", "New Name", "East 2", "Typed", "Directory's", "dcfd-9", "dcfd-10", "town 2"]);
        for s in &sys.sites {
            let kind = s.name_origin.as_ref().map(|o| o.kind);
            assert_eq!(named.iter().any(|n| n.site == s.id), kind == Some(OriginKind::RadioReference), "{}", s.name);
        }
        assert_eq!(sys.preferred_site, "New Name", "the preferred site follows its name");
        assert_eq!(c.name_problem(), None);
        assert_eq!(c.name_sites(c.systems[0].id, &heard, &listed, &rr()), [], "again: nothing new");
        assert!(!config(json!([])).name_sites(SystemId(99), &heard, &listed, &rr()).iter().any(|_| true), "no such system");
    }

    /// Whatever name is wanted, and whichever site it's for, the one given is one Start takes.
    #[test]
    fn a_free_site_name_is_one_start_takes() {
        for want in ["North", "north", "town", "fd", "dcfd", "A/B: C", " East \n Side ", "East", "Two 2", "Two"] {
            for sep in [" ", "-"] {
                for except in [None, Some(0), Some(1), Some(2)] {
                    let mut c = config(json!([{ "name": "North" }, {}, { "name": "East" }, { "name": "Two" }, { "name": "Two 2" }]));
                    let name = c.free_site_name(&c.systems[0], except, want, sep);
                    assert!(name.starts_with(&crate::config::clean_site_name(want)), "{want:?}: {name:?}");
                    match except {
                        Some(i) => c.systems[0].sites[i].name = name.clone(),
                        None => c.systems[0].sites.push(Site { name: name.clone(), ..Default::default() }),
                    }
                    assert_eq!(c.name_problem(), None, "{want:?} for {except:?}: {name:?}");
                }
            }
        }
        let c = config(json!([{ "name": "North" }, { "name": "East" }]));
        let free = |except, want| c.free_site_name(&c.systems[0], except, want, " ");
        assert_eq!([free(Some(0), "North"), free(None, "North"), free(None, "town"), free(None, "dcfd"), free(None, "/")], ["North", "North 2", "town 2", "dcfd", "-"]);
        assert_eq!(free(None, "  "), "", "nothing left of it: no name");
    }
}
