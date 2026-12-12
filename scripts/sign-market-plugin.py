"""Sign one reviewed marketplace ZIP and produce matching Windows and npm artifacts.

Requires Python 3.12, cryptography >= 41, and the Windows account that owns the signing key.
Only the 32-byte verification key goes into the desktop repository.
"""
import argparse
import base64
import ctypes
from ctypes import wintypes
import gzip
import hashlib
import io
import json
import os
from pathlib import Path, PureWindowsPath
import re
import tarfile
import tomllib
import zipfile

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

ROOT = Path(__file__).resolve().parents[1]
POLICY = ROOT / "crates/kotone-plugin/src/host/market"
PUBLIC = POLICY / "official-public-key.bin"
SIGNATURE = "kotone-signature.json"
CONTEXT = b"Kotone official plugin v1\n"


class Blob(ctypes.Structure):
    _fields_ = [("size", wintypes.DWORD), ("data", ctypes.c_void_p)]


def protect(data, *, encrypt):
    buf = ctypes.create_string_buffer(data)
    src, dest = Blob(len(data), ctypes.addressof(buf)), Blob()
    crypt = ctypes.windll.crypt32
    operation = crypt.CryptProtectData if encrypt else crypt.CryptUnprotectData
    if not operation(ctypes.byref(src), None, None, None, None, 1, ctypes.byref(dest)):
        raise ctypes.WinError()
    try:
        return ctypes.string_at(dest.data, dest.size)
    finally:
        ctypes.memset(dest.data, 0, dest.size)
        ctypes.windll.kernel32.LocalFree(ctypes.c_void_p(dest.data))


def signing_key(init):
    path = Path(os.environ["LOCALAPPDATA"]) / "Kotone/ReleaseKeys/plugins-ed25519.dpapi"
    if init:
        if PUBLIC.exists() or path.exists():
            raise SystemExit("A signing identity already exists. Do not overwrite or regenerate it.")
        key = Ed25519PrivateKey.generate()
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("xb") as stream:
            stream.write(protect(key.private_bytes_raw(), encrypt=True))
        with PUBLIC.open("xb") as stream:
            stream.write(key.public_key().public_bytes_raw())
    key = Ed25519PrivateKey.from_private_bytes(protect(path.read_bytes(), encrypt=False))
    if key.public_key().public_bytes_raw() != PUBLIC.read_bytes():
        raise SystemExit("The signing key does not match the desktop public key.")
    return key


def sign(archive, dest):
    with zipfile.ZipFile(archive) as source:
        data = {}
        seen = set()
        for item in source.infolist():
            name = item.filename
            if item.is_dir():
                continue
            if (name.casefold() in seen or name == SIGNATURE or PureWindowsPath(name).drive
                    or "\\" in name or ":" in name or any(part in ("", ".", "..")
                    or part.endswith((" ", ".")) for part in name.split("/"))):
                raise ValueError(f"Invalid, duplicate or already signed entry: {name}")
            data[name] = source.read(item)
            seen.add(name.casefold())
    manifest = tomllib.loads(data["plugin.toml"].decode("utf-8"))
    npm = json.loads(data["package.json"])
    plugin, version = manifest["id"], manifest["version"]
    if plugin not in {m["id"] for m in json.loads((POLICY / "migrations.json").read_bytes())}:
        raise ValueError("Not a registered migration")
    if not re.fullmatch(r"\d+\.\d+\.\d+(?:-rc\.\d+)?", version):
        raise ValueError("Invalid version")
    exe = f"kotone-plugin-{plugin}.exe"
    if (npm["name"] != f"@kotone-plugins/{plugin}" or npm["version"] != version
            or npm["kotone"] != {"id": plugin, "command": exe, "args": []}
            or SIGNATURE not in npm["files"] or exe not in data or "scripts" in npm
            or f"skills/{plugin}/SKILL.md" not in data):
        raise ValueError("Inconsistent release metadata")
    payload = json.dumps({
        "id": plugin, "version": version, "kotone": manifest["kotone"], "bridgeApi": manifest["bridge_api"],
        "files": {name: hashlib.sha256(value).hexdigest() for name, value in data.items()},
    }, sort_keys=True, separators=(",", ":")).encode()
    key = signing_key(False)
    signature = key.sign(CONTEXT + payload)
    key.public_key().verify(signature, CONTEXT + payload)
    data[SIGNATURE] = json.dumps({
        "signed": base64.b64encode(payload).decode(), "signature": base64.b64encode(signature).decode()
    }, indent=2).encode() + b"\n"
    dest.mkdir(parents=True, exist_ok=True)
    bundle = dest / f"{plugin}-{version}.zip"
    with zipfile.ZipFile(bundle, "w", compression=zipfile.ZIP_DEFLATED) as output:
        for name in sorted(data):
            output.writestr(zipfile.ZipInfo(name, (2000, 1, 1, 0, 0, 0)), data[name],
                            compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
    digest = hashlib.sha256(bundle.read_bytes()).hexdigest()
    bundle.with_suffix(".zip.sha256").write_text(f"{digest}  {bundle.name}\n", encoding="ascii", newline="\n")
    tgz = dest / f"kotone-plugins-{plugin}-{version}.tgz"
    with gzip.GzipFile(filename=str(tgz), mode="wb", mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w:") as output:
            for name in sorted(data):
                entry = tarfile.TarInfo(f"package/{name}")
                entry.size = len(data[name])
                entry.mode = 0o755 if name == exe else 0o644
                output.addfile(entry, io.BytesIO(data[name]))
    with tarfile.open(tgz) as t, zipfile.ZipFile(bundle) as z:
        if {f.name.removeprefix("package/"): t.extractfile(f).read() for f in t} != {n: z.read(n) for n in z.namelist()}:
            raise ValueError("ZIP and npm contents differ")
    print(bundle.name, digest, tgz.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--init", action="store_true", help="Create the signing identity once")
    parser.add_argument("archive", type=Path, nargs="?")
    parser.add_argument("dest", type=Path, nargs="?")
    args = parser.parse_args()
    if args.init and not args.archive and not args.dest:
        signing_key(True)
        print("Public key SHA-256", hashlib.sha256(PUBLIC.read_bytes()).hexdigest())
    elif args.archive and args.dest and not args.init:
        sign(args.archive, args.dest)
    else:
        parser.error("Use --init or <unsigned.zip> <out-dir>")
