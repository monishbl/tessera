"""minisign signatures, checked (and, for tests and authors with an
unencrypted key, made): the same reading as tools/native-install.py's
verify_minisign, here so the shell's scripts can use it (they run with -I
from the install's shell/assets/scripts, where tools/ isn't).

The format (https://jedisct1.github.io/minisign/): a public key is "Ed", an
8-byte key id and a 32-byte Ed25519 key; a signature file has the signature
("ED": over the file's BLAKE2b-512, "Ed": over the file), a trusted
comment, and a global signature over signature + trusted comment. Checked
with python-cryptography (one of Tessera's packages), or the minisign
program when that's missing; with neither, nothing is taken as signed.

A key id is shown as minisign shows it: the 8 bytes backwards, in hex
("13D1783A15B8915C" for Tessera's release key).
"""
import base64
import hashlib
import os
import shutil
import subprocess
import tempfile

# Tessera's release key (tools/tessera-ui.pub; a test keeps them the same)
TESSERA_KEY = "RWRckbgVOnjREzjnJuW7OPl+iF+D6YISTVCnN/qCIIylPZtHNlNTXoPB"
MAX_KEY_FILE = 4096
MAX_SIG_FILE = 4096


class BadKey(Exception):
    """Not a minisign public key"""


class BadSignature(Exception):
    """Not minisign's format, or it doesn't match"""


def _b64(line, err):
    try:
        return base64.b64decode(line.strip(), validate=True)
    except ValueError:
        raise err from None


def read_pubkey(text):
    """A public key (a minisign.pub file's text, or its base64 line alone):
    (key id bytes, 32 key bytes, the base64 line). Raises BadKey."""
    lines = [l.strip() for l in (text or "").splitlines() if l.strip() and not l.startswith("untrusted comment:")]
    if len(lines) != 1:
        raise BadKey("that isn't a minisign public key")
    raw = _b64(lines[0], BadKey("that isn't a minisign public key"))
    if len(raw) != 42 or raw[:2] != b"Ed":
        raise BadKey("that isn't a minisign public key")
    return raw[2:10], raw[10:], base64.b64encode(raw).decode()


def key_id(keyid):
    """minisign's way of showing a key id"""
    return keyid[::-1].hex().upper()


def read_sig(text):
    """A .minisig file's parts: {alg, keyid, sig, trusted, global}. Raises
    BadSignature."""
    bad = BadSignature("the signature file isn't minisign's format")
    lines = (text or "").splitlines()
    if len(lines) < 4 or not lines[0].startswith("untrusted comment:") or not lines[2].startswith("trusted comment: "):
        raise bad
    sig = _b64(lines[1], bad)
    if len(sig) != 74 or sig[:2] not in (b"Ed", b"ED"):
        raise bad
    glob = _b64(lines[3], bad)
    if len(glob) != 64:
        raise bad
    return {"alg": sig[:2], "keyid": sig[2:10], "sig": sig[10:], "trusted": lines[2][len("trusted comment: "):], "global": glob,
            "text": text}


def verify(pubkey_b64, data, parsed):
    """Raises BadSignature unless PARSED (read_sig's) is a good signature of
    DATA by the key (read_pubkey's base64 line); returns its trusted comment"""
    keyid, key, _ = read_pubkey(pubkey_b64)
    if parsed["keyid"] != keyid:
        raise BadSignature("it's signed with another key")
    message = hashlib.blake2b(data, digest_size=64).digest() if parsed["alg"] == b"ED" else data
    try:
        from cryptography.exceptions import InvalidSignature
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
    except ImportError:
        return _verify_with_program(pubkey_b64, data, parsed)
    pk = Ed25519PublicKey.from_public_bytes(key)
    try:
        pk.verify(parsed["sig"], message)
        pk.verify(parsed["global"], parsed["sig"] + parsed["trusted"].encode())
    except InvalidSignature:
        raise BadSignature("its signature doesn't match") from None
    return parsed["trusted"]


def _verify_with_program(pubkey_b64, data, parsed):
    if not shutil.which("minisign"):
        raise BadSignature("nothing here can check signatures (python-cryptography or minisign)")
    with tempfile.TemporaryDirectory(prefix="tessera-verify-") as d:
        files = (("key.pub", ("untrusted comment: key\n%s\n" % pubkey_b64).encode()), ("file", data), ("file.minisig", parsed["text"].encode()))
        for name, content in files:
            with open(os.path.join(d, name), "wb") as f:
                f.write(content)
        r = subprocess.run(["minisign", "-V", "-q", "-p", os.path.join(d, "key.pub"), "-m", os.path.join(d, "file")],
                           capture_output=True, timeout=30)
    if r.returncode != 0:
        raise BadSignature("its signature doesn't match")
    return parsed["trusted"]


# ── Making them (tests; an unencrypted key, minisign -G -W) ─────────────
def public_text(keyid, public):
    """A minisign.pub file's text"""
    return "untrusted comment: minisign public key %s\n%s\n" % (key_id(keyid), base64.b64encode(b"Ed" + keyid + public).decode())


def secret_text(keyid, seed, public):
    """An unencrypted minisign secret key's text (as minisign -G -W writes)"""
    sk = seed + public
    chk = hashlib.blake2b(b"Ed" + keyid + sk, digest_size=32).digest()
    raw = b"Ed" + b"\x00\x00" + b"B2" + b"\x00" * 32 + b"\x00" * 16 + keyid + sk + chk
    return "untrusted comment: minisign secret key\n%s\n" % base64.b64encode(raw).decode()


def read_secret(text):
    """An unencrypted minisign secret key: (key id, 32-byte seed). Raises
    BadKey (a password-protected one: sign with minisign -Sm instead)."""
    lines = [l.strip() for l in (text or "").splitlines() if l.strip() and not l.startswith("untrusted comment:")]
    raw = _b64(lines[0], BadKey("that isn't a minisign secret key")) if len(lines) == 1 else b""
    if len(raw) != 158 or raw[:2] != b"Ed" or raw[4:6] != b"B2":
        raise BadKey("that isn't a minisign secret key")
    if raw[2:4] != b"\x00\x00":
        raise BadKey("that key has a password: sign with minisign -Sm instead")
    keyid, sk, chk = raw[54:62], raw[62:126], raw[126:158]
    if hashlib.blake2b(b"Ed" + keyid + sk, digest_size=32).digest() != chk:
        raise BadKey("that secret key is damaged")
    return keyid, sk[:32]


def sign(secret, data, trusted="", prehash=True):
    """A .minisig file's text for DATA by an unencrypted secret key's text"""
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    keyid, seed = read_secret(secret)
    sk = Ed25519PrivateKey.from_private_bytes(seed)
    alg = b"ED" if prehash else b"Ed"
    sig = sk.sign(hashlib.blake2b(data, digest_size=64).digest() if prehash else data)
    glob = sk.sign(sig + trusted.encode())
    return "untrusted comment: signature from tessera secret key\n%s\ntrusted comment: %s\n%s\n" % (
        base64.b64encode(alg + keyid + sig).decode(), trusted, base64.b64encode(glob).decode())
