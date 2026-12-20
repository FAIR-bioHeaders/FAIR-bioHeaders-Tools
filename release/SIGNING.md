# Release signing key

FAIR bioHeaders signs its Maven Central artifacts
(`io.github.fair-bioheaders:*`) with one project key, not a maintainer's
personal key. Maven Central requires a detached OpenPGP signature (`.asc`)
on every file it accepts.

| | |
|---|---|
| User ID | `FAIR bioHeaders Release Signing <info@fhref.org>` |
| Fingerprint | `BF09 EC8A 3533 3B6D 34B5  06AE 4C31 313E AB54 9FE7` |
| Algorithm | RSA 4096, signing and certification (`[SC]`) |
| Created | 2026-12-20 (UTC) |
| Expires | 2028-12-19 |
| Public key | [`release-signing-key.asc`](release-signing-key.asc) |
| Key servers | [keys.openpgp.org](https://keys.openpgp.org/search?q=BF09EC8A35333B6D34B506AE4C31313EAB549FE7), [keyserver.ubuntu.com](https://keyserver.ubuntu.com/pks/lookup?op=index&search=0xBF09EC8A35333B6D34B506AE4C31313EAB549FE7) |

keys.openpgp.org shows the user ID only after the address has confirmed
it by email; it serves the key by fingerprint either way, which is all
Maven Central needs.

The npm package and the PyPI distribution are not signed with this key:
they carry GitHub build-provenance attestations (npm, GitHub Release
files) and PEP 740 trusted-publishing attestations (PyPI) instead.

## Retired keys

| Fingerprint | Status |
|---|---|
| `8EA6 9A00 6801 A045 6299  6E9E 107C 2065 B1E1 F762` | Revoked 2026-12-20 (key no longer usable: its passphrase was not retained). Created the same day; never used to sign a release. The revocation is published on both key servers. |

Never accept a signature from a retired key.

## Verifying a download

```bash
gpg --import release/release-signing-key.asc      # or: gpg --recv-keys BF09EC8A35333B6D34B506AE4C31313EAB549FE7
gpg --verify fair-bioheaders-core-wasm-X.Y.Z.jar.asc fair-bioheaders-core-wasm-X.Y.Z.jar
```

`gpg --verify` must report a good signature from the fingerprint above.
Compare the full fingerprint, not the short key ID.

## Custody and backup

- **No single point of failure.** Both maintainers (Adam Wright, David
  Molik) can recover the key. An encrypted export of the secret key and its
  revocation certificate are kept in private storage that only the two
  maintainers can access. The passphrase is stored separately from that
  copy and was shared between the maintainers out of band.
- **Never in a repository.** No secret key material, passphrase or
  revocation certificate is committed to any FAIR-bioHeaders repository,
  in any form, encrypted or not. Only the public key lives here.
- **Who signs.** The protected, manually triggered
  [`maven-central.yml`](../.github/workflows/maven-central.yml) workflow signs
  the four Maven files of an attested release. The armored secret key and its
  passphrase are secrets (`MAVEN_GPG_PRIVATE_KEY`, `MAVEN_GPG_PASSPHRASE`) of
  the `maven-central` environment, which requires a maintainer's approval
  before any job can read them. The workflow imports the key into a
  throwaway `GNUPGHOME`, refuses any key whose fingerprint is not the one
  above, verifies each signature and deletes the key at the end. A
  maintainer can still sign locally (the manual route in
  [ENGINE-RELEASE.md](ENGINE-RELEASE.md), "The Wasm packages"). Rotating
  or revoking the key means updating that environment secret too. A later
  hardening option: export only a signing subkey for CI
  (`gpg --export-secret-subkeys`), keeping the primary key offline; the
  workflow's fingerprint checks would then name the subkey.

## Expiry and rotation

- **Before expiry** (by 2028-11), extend it rather than make a new key, so
  verifiers keep the same fingerprint:
  ```bash
  gpg --quick-set-expire BF09EC8A35333B6D34B506AE4C31313EAB549FE7 2y
  gpg --armor --export BF09EC8A35333B6D34B506AE4C31313EAB549FE7 > release/release-signing-key.asc
  gpg --keyserver hkps://keyserver.ubuntu.com --send-keys BF09EC8A35333B6D34B506AE4C31313EAB549FE7
  ```
  Then upload the public key again at <https://keys.openpgp.org/upload>,
  refresh the encrypted backup, and commit the refreshed
  `release-signing-key.asc` with the new Expires row above in one PR.
- **Rotation to a new key** (planned change, or loss without compromise):
  create the new key the same way, publish it, sign the new public key
  with the old one if the old one is still available, add the new key here
  (keep the old one listed with its validity dates), and announce the
  change on the release notes of the next version.

## If the key is compromised or lost

1. Take the revocation certificate from the backup. Its armour line starts
   with a `:` guard character that stops accidental import; delete that one
   character, then import and publish it (this works without the secret
   key or passphrase):
   ```bash
   gpg --import fhr-release-key-REVOCATION.rev
   gpg --keyserver hkps://keyserver.ubuntu.com --send-keys BF09EC8A35333B6D34B506AE4C31313EAB549FE7
   ```
   and upload the revoked public key (`gpg --armor --export ...`) at
   <https://keys.openpgp.org/upload>.
2. Mark the key as revoked in this file and open an issue describing which
   releases are affected.
3. Rotate to a new key as above. Published Maven Central artifacts cannot be
   replaced; a compromised release is superseded by a new version signed
   with the new key.
