# macOS signing

CI signs the macOS app and DMG with a Developer ID certificate and, for a
release, has Apple notarize them, so the app opens without a trip to System Settings → Privacy &
Security. The steps are in `.github/workflows/build.yml` ("Signing identity")
and `packaging/package.sh` (`macos`); all they need is six repository secrets.
Without them the app is signed ad hoc, as it is for pull requests from forks.

| Secret | What it is |
|---|---|
| `MACOS_CERT_P12` | The certificate and its private key, exported as a `.p12`, base64 |
| `MACOS_CERT_PASSWORD` | The password the `.p12` was exported with |
| `MACOS_SIGN_IDENTITY` | `Developer ID Application: Luke Berndt (C6YB96DK77)` |
| `APPLE_TEAM_ID` | `C6YB96DK77` |
| `APPLE_ID` | The Account Holder's Apple ID (App Store Connect → Users and Access) |
| `APPLE_APP_PASSWORD` | An app-specific password for that Apple ID, for notarization |

## When to redo this

- **The certificate expires.** The current one runs to **December 29, 2027**.
  Make a new one ([1](#1-make-the-certificate)), then redo [2](#2-check-it-on-the-mac)
  to [4](#4-set-the-secrets) for `MACOS_CERT_P12` and `MACOS_CERT_PASSWORD`.
  Apps signed before the expiry keep working (they are signed with a timestamp).
- **The Apple ID password changes.** That revokes every app-specific password:
  make a new one ([3](#3-make-the-app-specific-password)) and set
  `APPLE_APP_PASSWORD` again.
- **A new Mac or a new maintainer.** The private key lives only in the keychain
  of the Mac that made the request, and in the `MACOS_CERT_P12` secret. Nothing
  on the new Mac is needed for CI; only for signing locally.

- **Another team signs the releases.** The app only replaces itself with one signed by the team that signed it
  ([Architecture §16.5](architecture.md#165-a-macs-app)), so everyone has to install that release by hand, once. A new
  certificate of the same team changes nothing. A release signed ad hoc, without the secrets, isn't installed by the app
  either, and doesn't update itself.

## 1. Make the certificate

Only the team's **Account Holder** can make a Developer ID certificate. Xcode
(Settings → Apple Accounts → Manage Certificates) may refuse with *"This
operation can only be performed by the Account Holder"* even when you are one:
it showed the role as Admin while App Store Connect showed "Account Holder,
Admin". The website works:

1. **Keychain Access** → Keychain Access menu → Certificate Assistant →
   **Request a Certificate From a Certificate Authority…**. Your Apple ID email,
   any common name, CA email blank, **Saved to disk**. This makes the private
   key in the login keychain.
2. [developer.apple.com/account](https://developer.apple.com/account) →
   Certificates, IDs & Profiles → Certificates → **+** → **Developer ID
   Application** (profile type **G2 Sub-CA**). Upload the request, download the
   `.cer`.
3. Install the `.cer` into the **login** keychain, on the same Mac as step 1:
   drag it onto *login* in Keychain Access. Double-clicking it may put it in
   *System*, away from its key, and then it is no identity at all.

If Developer ID Application is greyed out, look for an agreement to accept at
developer.apple.com/account or App Store Connect → Business.

## 2. Check it on the Mac

```sh
security find-identity -v -p codesigning
```

It should list `"Developer ID Application: Luke Berndt (C6YB96DK77)"`. If it
says `0 valid identities found`:

- **"Certificate is not trusted"** in Keychain Access: Apple's intermediate
  certificate is missing (Xcode usually installs it). Get **Developer ID – G2**
  from [apple.com/certificateauthority](https://www.apple.com/certificateauthority/):
  ```sh
  curl -fsSLO https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer
  security add-certificates -k ~/Library/Keychains/login.keychain-db DeveloperIDG2CA.cer
  ```
- **The certificate is in the System keychain**: delete it there and add it to
  login. `security find-identity -p codesigning` (without `-v`) lists it even
  when it isn't valid, which tells the two cases apart.

## 3. Make the app-specific password

Notarization signs in to Apple as the Apple ID in `APPLE_ID`, with an
app-specific password, not the real one.

[account.apple.com](https://account.apple.com) (as that Apple ID) → Sign-In and
Security → **App-Specific Passwords** → **+**, label it `trunk-pro notarize`.
It is shown once, as `abcd-efgh-ijkl-mnop`; the dashes are part of it. (No
App-Specific Passwords there: the Apple ID needs two-factor authentication.)

Check it before CI does:

```sh
xcrun notarytool history --apple-id <apple id> --team-id C6YB96DK77 --password '<app password>'
```

An empty list is a pass; an authentication error is a wrong password or Apple ID.

## 4. Set the secrets

Export the certificate with its key. Keychain Access → login → My Certificates
→ expand **Developer ID Application: Luke Berndt** so the key shows → right-click
→ Export → `.p12`, with a password. Or:

```sh
security export -k ~/Library/Keychains/login.keychain-db -t identities -f pkcs12 -P '<p12 password>' -o ~/devid.p12
```

Keep the `.p12` in your home folder, **not Downloads, Desktop or Documents**:
macOS won't let Terminal read those (`Operation not permitted`), the pipe below
then sends nothing, and `gh` stores an empty secret and reports success. Check
the file reads first:

```sh
base64 -i ~/devid.p12 | head -c 40; echo
```

Then set the secrets. Leave `--body` off for passwords: `gh` asks for the value,
and zsh can't mangle it (an unquoted `[`, `*`, `?` or `#` gives
`zsh: bad pattern`; a value without `--body` gives
`accepts at most 1 arg(s), received 2`).

```sh
R=TrunkRecorder/trunk-recorder-pro
base64 -i ~/devid.p12 | gh secret set MACOS_CERT_P12 -R $R
gh secret set MACOS_CERT_PASSWORD -R $R
gh secret set MACOS_SIGN_IDENTITY -R $R --body "Developer ID Application: Luke Berndt (C6YB96DK77)"
gh secret set APPLE_TEAM_ID       -R $R --body "C6YB96DK77"
gh secret set APPLE_ID            -R $R --body "<apple id>"
gh secret set APPLE_APP_PASSWORD  -R $R
rm ~/devid.p12
gh secret list -R $R
```

## 5. Run a build

```sh
gh workflow run build -R TrunkRecorder/trunk-recorder-pro --ref main
```

A run on `main` builds and signs the packages and releases nothing. It tests the
certificate: in the macOS job, "Signing identity" says `1 identity imported`. A
wrong `.p12` password fails here.

It doesn't notarize: only a release tag (`v*`) does, since Apple can keep a build
waiting for hours. So check the Apple ID and its app-specific password with
`notarytool history` ([3](#3-make-the-app-specific-password)) before a release.
In the release's macOS job, "Package" says `status: Accepted`, then `The staple
and validate action worked!` for the DMG. If it ends `Invalid`, Apple's log says why:

```sh
xcrun notarytool log <submission id> --apple-id <apple id> --team-id C6YB96DK77 --password '<app password>'
```

To check a release's DMG after downloading it: `spctl -a -vvv -t install trunk-pro-*-macos.dmg`
should say `source=Notarized Developer ID`.
