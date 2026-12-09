# Look packs and who signed them

A look (`<name>.tessera-look`, Settings → Appearance → Share a look) is a
gzipped tar of `look.json`, `settings.json` and up to three pictures. On
import every member, setting and value is checked against the allow-list in
`shell/assets/scripts/settings-backup.py` (LOOK_KEYS), signed or not.

## Signing

The signature is minisign's own, detached, over the whole file, kept beside
it as `<name>.tessera-look.minisig`. Share both files.

    minisign -Sm "Pink glass.tessera-look"            # your usual (password-protected) key
    settings-backup.py sign-look "Pink glass.tessera-look" --key ~/.minisign/minisign.key
                                                      # an unencrypted key (minisign -G -W) only

Publish your public key (`minisign.pub`) where people know it's yours, with
its key id (minisign prints it; Tessera shows it the same way).

Why detached and not inside the archive: minisign signs it as it is, so any
minisign key and the minisign program work unchanged, and the archive's own
checks stay exactly as they were. Tessera doesn't read password-protected
secret keys; `sign-look` is for unencrypted ones.

## Trusting authors

The keyring is `~/.config/tessera/trusted-authors.json` (0600), a list of
`{name, key_id, public_key, added}`. Tessera's release key
(`tools/tessera-ui.pub`, key 13D1783A15B8915C) is always trusted and can't
be removed. A key whose id is already held by another key is refused.

    settings-backup.py authors list
    settings-backup.py authors trust minisign.pub --name "Sam"
    settings-backup.py authors untrust <key id>

## What import says

| State | Shown | Import |
|---|---|---|
| trusted | Signed by *name* | applies |
| unknown | Signed by an unknown author (key *id*) | `--anyway`, or `--trust-key <their .pub> [--trust-name N]`: the signature must check with that key, which is then trusted |
| unsigned | Not signed | only with `--anyway` ("Apply anyway") |
| bad | This look's signature doesn't match | refused, whatever the flags |

A `.minisig` that isn't minisign's format, or is a link, counts as bad,
never as unsigned. A key id only says which key to check with: a known id
is checked with the keyring's key alone. With neither python-cryptography
nor the minisign program, nothing counts as signed (bad).

In Settings the same: Trust… asks for the author's `.pub` file, checks the
signature with it, then asks "Trust *author*?" before anything is added.
Trusted authors are listed under Share a look, with Remove.
