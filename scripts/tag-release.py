#!/usr/bin/env python3
"""Preview or create a local, annotated Ridge release tag. Never push it."""

import argparse
import re
import subprocess
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
VERSION = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")


def output(*command):
    return subprocess.check_output(command, cwd=ROOT, text=True).strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--create", action="store_true", help="create the tag at the current commit")
    args = parser.parse_args()

    head = output("git", "rev-parse", "--verify", "HEAD")
    if output("git", "status", "--porcelain"):
        raise SystemExit("Commit or remove local changes before tagging a release.")

    # Cargo checks the lockfile. A checkout named ridge can omit the package name.
    package = output("cargo", "pkgid", "--locked", "-p", "ridge")
    version = package.split("#")[-1].split("@")[-1]
    tag = "v" + version
    current = VERSION.fullmatch(tag)
    if not current:
        raise SystemExit("Use a plain major.minor.patch version for a release.")

    print(f"Ridge {tag} at {head}")
    for previous in output("git", "tag", "--list", "v*").splitlines():
        match = VERSION.fullmatch(previous)
        if match and tuple(map(int, match.groups())) >= tuple(map(int, current.groups())):
            raise SystemExit(f"Already tagged {previous}. Choose a newer version for the next release.")

    if args.create:
        subprocess.run(["git", "tag", "-a", tag, head, "-m", f"Ridge {version}"], cwd=ROOT, check=True)
        print(f"Created local tag {tag}.")
    else:
        print("Preview only. Use --create to tag this commit locally.")


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        raise SystemExit(error.returncode)
