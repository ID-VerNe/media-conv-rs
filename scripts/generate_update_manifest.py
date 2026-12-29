"""Generate SHA256SUMS, its Ed25519 signature, and update.json for a release.

Modeled after abdm-rs's scripts/generate_update_manifest.py.
The signing key is read from UPDATE_SIGNING_KEY as a PKCS#8 PEM Ed25519 private key.
Keep the matching public key constant in sync inside mc-update when rotating keys.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import sys
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import quote

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

SIGNING_CONTEXT = "media-conv release "


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def load_signing_key() -> Ed25519PrivateKey:
    pem = os.environ.get("UPDATE_SIGNING_KEY", "").strip()
    if not pem:
        raise SystemExit(
            "UPDATE_SIGNING_KEY is not set; configure the repository secret before releasing"
        )
    key = serialization.load_pem_private_key(pem.encode("utf-8"), password=None)
    if not isinstance(key, Ed25519PrivateKey):
        raise SystemExit("UPDATE_SIGNING_KEY must be an Ed25519 private key")
    return key


def asset_entry(path: Path, base_url: str) -> dict[str, object]:
    sha = sha256_file(path)
    return {
        "name": path.name,
        "size": path.stat().st_size,
        "sha256": sha,
        "url": base_url + quote(path.name),
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--repo",
        default=os.environ.get("GITHUB_REPOSITORY", ""),
        help="GitHub repository in owner/name form",
    )
    parser.add_argument("--version", required=True)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--dist-dir", required=True)
    parser.add_argument("--notes-file", required=True)
    args = parser.parse_args()

    if not args.repo or "/" not in args.repo:
        raise SystemExit("--repo (or GITHUB_REPOSITORY) must be set to owner/name")

    dist = Path(args.dist_dir)
    portable_name = f"media-conv-{args.version}-portable-x64.zip"
    installer_name = f"media-conv-{args.version}-setup.exe"
    portable = dist / portable_name
    installer = dist / installer_name

    if not portable.is_file():
        raise SystemExit(f"missing required release asset: {portable}")

    assets = [portable]
    if installer.is_file():
        assets.insert(0, installer)

    sums = "".join(f"{sha256_file(asset)}  {asset.name}\n" for asset in assets)

    signing_key = load_signing_key()
    message = f"{SIGNING_CONTEXT}{args.version}\n{sums}".encode("utf-8")
    signature = signing_key.sign(message)
    try:
        signing_key.public_key().verify(signature, message)
    except InvalidSignature as exc:  # pragma: no cover - defensive self-check
        raise SystemExit(f"generated signature failed verification: {exc}") from exc
    sig_b64 = base64.b64encode(signature).decode("ascii")

    notes = Path(args.notes_file).read_text(encoding="utf-8").strip()
    base_url = f"https://github.com/{args.repo}/releases/download/{quote(args.tag)}/"
    manifest: dict[str, object] = {
        "schema": 1,
        "version": args.version,
        "tag": args.tag,
        "published_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "html_url": f"https://github.com/{args.repo}/releases/tag/{quote(args.tag)}",
        "notes": notes,
        "portable": asset_entry(portable, base_url),
        "signed": {"sums": sums, "sig": sig_b64},
    }
    if installer.is_file():
        manifest["installer"] = asset_entry(installer, base_url)

    (dist / "SHA256SUMS").write_text(sums, encoding="utf-8", newline="\n")
    (dist / "SHA256SUMS.sig").write_text(sig_b64 + "\n", encoding="utf-8", newline="\n")
    (dist / "update.json").write_text(
        json.dumps(manifest, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
        newline="\n",
    )
    print(
        f"generated update.json for v{args.version}: "
        + ", ".join(f"{a.name} ({a.stat().st_size} bytes)" for a in assets)
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
