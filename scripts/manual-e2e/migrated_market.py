"""Install a migrated plugin in a fresh real-machine test home, before starting Kotone."""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import zipfile

REPO = Path(__file__).resolve().parents[2]
PLUGINS = Path(os.environ.get("KOTONE_TEST_MARKET_PLUGINS") or REPO.parent / "kotone-plugins").resolve()
CASES = {
    "cs2": ("cs2-gsi-real", "KOTONE_CS2_DIR", "fake-cs2"),
    "genshin": ("genshin-e2e", "KOTONE_BETTERGI_DIR", "BetterGI"),
}


def guard_test_home(plugin, exe, env):
    """Refuse redirected test directories (including junctions) before any cleanup or install."""
    folder, override, fake = CASES[plugin]
    work = REPO / "target" / folder
    if not Path(exe).is_file() or Path(exe).resolve().parent.name.lower() != "debug":
        raise SystemExit(f"STOP: build and use the debug Kotone CLI: {exe}")
    for key, expected in (("KOTONE_HOME", work / "home"), (override, work / fake),
                          ("WEBVIEW2_USER_DATA_FOLDER", work / "webview")):
        if not env.get(key) or Path(env[key]).resolve() != expected:
            raise SystemExit(f"STOP: {key} must point to {expected}")
    if plugin == "cs2":
        lock_dir = REPO / "target" / "tmp"
        if lock_dir.resolve() != lock_dir:
            raise SystemExit(f"STOP: redirected lock directory: {lock_dir}")
    env.pop("KOTONE_DEV_PLUGINS", None)
    env.pop("KOTONE_TOOL_SERVICE_DIR", None)


def install_plugin(plugin, exe, env):
    guard_test_home(plugin, exe, env)
    home = Path(env["KOTONE_HOME"])
    if {p.name for p in home.iterdir()} != {"config.json"}:
        raise SystemExit(f"STOP: expected a fresh test home: {home}")
    archive = PLUGINS / "release-dist" / "0.2.4" / f"{plugin}-0.2.0.zip"
    sidecar = archive.with_suffix(".zip.sha256")
    if not archive.is_file() or not sidecar.is_file():
        raise SystemExit(f"STOP: missing the official package or its .sha256 sidecar: {archive}")
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    if sidecar.read_text(encoding="ascii").split()[:1] != [digest]:
        raise SystemExit(f"STOP: SHA-256 mismatch: {archive}")
    subprocess.run([exe, "plugin", "install", str(archive), "--sha256", digest],
                   env=env, stdin=subprocess.DEVNULL, check=True, timeout=90)

    # The CLI verifies the official signature before installation. Compare the exact extracted tree too.
    with zipfile.ZipFile(archive) as z:
        expected = {n: hashlib.sha256(z.read(n)).hexdigest() for n in z.namelist()}
    package = home / "plugins" / plugin / "package"
    files = {p.relative_to(package).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest()
             for p in package.rglob("*") if p.is_file()}
    if "kotone-signature.json" not in expected or files != expected:
        raise SystemExit(f"STOP: installed {plugin} does not match {archive}")
    servers = json.loads((home / "mcp.json").read_text(encoding="utf-8"))["mcpServers"]
    if servers != {plugin: {"command": str(package / f"kotone-plugin-{plugin}.exe")}}:
        raise SystemExit(f"STOP: unexpected launch configuration in {home / 'mcp.json'}")

    # Mirror ServerSpec::fingerprint for this command-only entry. Keep source switches and fake paths.
    canonical = json.dumps(servers[plugin], ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    config_path = home / "config.json"
    config = json.loads(config_path.read_text(encoding="utf-8"))
    config["plugins"][plugin]["settings"]["trusted"] = hashlib.sha256(canonical).hexdigest()[:16]
    config_path.write_text(json.dumps(config, ensure_ascii=False, indent=2), encoding="utf-8")
    # First-tier bundled automation outputs only (cards and lines). No extra tools or game input.
    permissions = {"pluginAutomations": {plugin: {"builtin": False, "accepted": True}}}
    (home / "permissions.json").write_text(json.dumps(permissions), encoding="utf-8")
