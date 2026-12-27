# SPDX-License-Identifier: Apache-2.0
"""Checks the crate policy (adr/0004), besides what cargo-deny checks
(deny.toml: licenses, advisories, sources):

- every crate a netsim crate depends on directly (on any platform, under its
  own name when renamed) is on the allowed list, and pinned to an exact version
  (`=x.y.z`);
- every crate version in Cargo.lock was published at least two weeks ago,
  but for those of EXCEPTIONS: a version that fixes a RustSec advisory or
  replaces a yanked version, before it is two weeks old;
- the copy of openEaC's Black-box Tests (examples/openeac-blackbox/), a
  workspace of its own, follows the same rules, and locks only crates of
  Cargo.lock at the same versions (so the age check covers them).

For the ages, it asks crates.io about each crate version: one request a second,
as its crawler policy asks.

    python3 rust/check_crates.py [--days 14] [--fix]

--fix moves each crate that is too young back to its newest version that is
old enough and semver-compatible (cargo update --precise), then checks again.
"""
import argparse
import datetime
import json
import subprocess
import sys
import time
import tomllib
import urllib.request
from pathlib import Path

LOCK = Path(__file__).resolve().parent / "Cargo.lock"
# adr/0004's allowed list; criterion only for benchmarks.
ALLOWED = {"starlark", "serde", "serde_json", "crossbeam-channel", "clap", "axum", "tokio", "futures-core", "regex", "libloading"}
ALLOWED_DEV = ALLOWED | {"criterion"}
BLACKBOX = LOCK.parent.parent / "examples" / "openeac-blackbox"
API = "https://crates.io/api/v1/crates/{name}/{version}"
AGENT = "netsim-crate-age-check (adr/0004)"
# adr/0004's exception to the age rule: (name, version) -> the advisory it
# fixes, or the yanked version it replaces. Remove an entry once that version
# is two weeks old: the check then says it is no longer needed.
EXCEPTIONS = {
    ("serde_json", "1.0.157"): "RUSTSEC-2026-0649, RUSTSEC-2026-0650, RUSTSEC-2026-0659 in 1.0.154",
    ("serde", "1.0.230"): "1.0.229 yanked",
    ("serde_core", "1.0.230"): "1.0.229 yanked",
    ("serde_derive", "1.0.230"): "1.0.229 yanked",
}


def published(name, version):
    request = urllib.request.Request(API.format(name=name, version=version), headers={"User-Agent": AGENT})
    with urllib.request.urlopen(request, timeout=30) as answer:
        return datetime.datetime.fromisoformat(json.load(answer)["version"]["created_at"])


def semver(version):
    core = version.split("+")[0].split("-")[0]
    return tuple(int(x) for x in core.split(".")), "-" in version.split("+")[0]


def compatible(a, b):
    """Cargo's caret rule: the same major, or the same 0.minor, or the same 0.0.patch."""
    (x, _), (y, _) = semver(a), semver(b)
    if x[0]:
        return x[0] == y[0]
    if x[1]:
        return x[:2] == y[:2]
    return x == y


def older_version(name, version, cutoff):
    request = urllib.request.Request(f"https://crates.io/api/v1/crates/{name}", headers={"User-Agent": AGENT})
    with urllib.request.urlopen(request, timeout=30) as answer:
        versions = json.load(answer)["versions"]
    candidates = [v["num"] for v in versions
                  if not v["yanked"] and not semver(v["num"])[1] and compatible(version, v["num"])
                  and datetime.datetime.fromisoformat(v["created_at"]) <= cutoff
                  and semver(v["num"])[0] < semver(version)[0]]
    return max(candidates, key=lambda v: semver(v)[0]) if candidates else None


def check(days):
    """The crates of Cargo.lock younger than `days`, as (name, version,
    published), and the EXCEPTIONS that are old enough now, or not locked."""
    with open(LOCK, "rb") as f:
        packages = [p for p in tomllib.load(f)["package"] if p.get("source", "").startswith("registry+")]
    now = datetime.datetime.now(datetime.timezone.utc)
    young = []
    unneeded = set(EXCEPTIONS) - {(p["name"], p["version"]) for p in packages}
    for i, p in enumerate(packages):
        if i:
            time.sleep(1)
        key = (p["name"], p["version"])
        when = published(*key)
        if (now - when).days >= days:
            if key in EXCEPTIONS:
                unneeded.add(key)
        elif key not in EXCEPTIONS:
            young.append((*key, when))
    return len(packages), young, sorted(unneeded)


def registry_packages(lock):
    with open(lock, "rb") as f:
        return {(p["name"], p["version"]) for p in tomllib.load(f)["package"] if p.get("source", "").startswith("registry+")}


def direct_dependencies():
    """Problems with the direct dependencies of the workspace's crates, and of the copy of the Black-box Tests."""
    with open(LOCK.parent / "Cargo.toml", "rb") as f:
        members = [LOCK.parent / m for m in tomllib.load(f)["workspace"]["members"]] + [BLACKBOX]
    problems = []
    for name, version in sorted(registry_packages(BLACKBOX / "Cargo.lock") - registry_packages(LOCK)):
        problems.append(f"examples/openeac-blackbox/Cargo.lock: {name} {version} is not in rust/Cargo.lock")
    for directory in members:
        member = directory.name
        with open(directory / "Cargo.toml", "rb") as f:
            manifest = tomllib.load(f)
        # The dependency tables, and those of each platform ([target.'cfg(...)'.dependencies]).
        scopes = [("", manifest)] + [(f"target.{t}.", tables) for t, tables in manifest.get("target", {}).items()]
        for prefix, tables in scopes:
            for table, allowed in (("dependencies", ALLOWED), ("build-dependencies", ALLOWED), ("dev-dependencies", ALLOWED_DEV)):
                for name, spec in tables.get(table, {}).items():
                    if isinstance(spec, dict) and "path" in spec:
                        continue  # one of ours
                    version = spec if isinstance(spec, str) else spec.get("version", "")
                    crate = spec.get("package", name) if isinstance(spec, dict) else name  # a renamed dependency
                    if crate not in allowed:
                        problems.append(f"{member}: {prefix}{table} {crate} is not on adr/0004's allowed list")
                    if not version.startswith("="):
                        problems.append(f"{member}: {prefix}{table} {name} = {version!r} is not an exact version (=x.y.z)")
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--days", type=int, default=14)
    parser.add_argument("--fix", action="store_true", help="move crates that are too young back to older versions")
    args = parser.parse_args()
    problems = direct_dependencies()
    for line in problems:
        print(line)
    if problems:
        sys.exit(1)
    now = datetime.datetime.now(datetime.timezone.utc)
    cutoff = now - datetime.timedelta(days=args.days)
    for _ in range(5 if args.fix else 1):
        count, young, unneeded = check(args.days)
        for name, version, when in young:
            print(f"{name} {version}: published {when:%Y-%m-%d}, {(now - when).days} days ago")
        for name, version in unneeded:
            print(f"note: EXCEPTIONS: {name} {version} is no longer needed (old enough, or not locked): remove it")
        excepted = len(EXCEPTIONS) - len(unneeded)
        print(f"{count} crates, {len(young)} younger than {args.days} days" + (f" ({excepted} more, as exceptions)" if excepted else ""))
        if not young or not args.fix:
            break
        for name, version, _ in young:
            with open(LOCK, "rb") as f:  # moving one may have moved another (an exact requirement)
                if not any(q["name"] == name and q["version"] == version for q in tomllib.load(f)["package"]):
                    continue
            time.sleep(1)
            older = older_version(name, version, cutoff)
            if older is None:
                sys.exit(f"{name} {version}: no compatible version is {args.days} days old: pin an older dependent")
            print(f"  {name} {version} -> {older}")
            subprocess.run(["cargo", "update", "--quiet", "-p", f"{name}@{version}", "--precise", older], cwd=LOCK.parent, check=True)
    sys.exit(1 if young else 0)


if __name__ == "__main__":
    main()
