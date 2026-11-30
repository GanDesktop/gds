"""Install license notices for the exact Cargo artifacts used in both release builds."""

import hashlib
import json
import os
import re
from pathlib import Path
import sys
import tomllib


def manifest(path):
    return tomllib.loads(path.read_text())


def workspace(root):
    for parent in (root, *root.parents):
        path = parent / "Cargo.toml"
        if path.is_file():
            data = manifest(path)
            if "workspace" in data:
                return parent, data["workspace"].get("package", {})
    return root, {}


def notice(path):
    name = path.name.upper()
    words = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE", "OFL")
    # Crates use both LICENSE-MIT and licenses/MIT.txt layouts.
    return any(name == word or name.startswith((word + ".", word + "-", word + "_")) for word in words) or (
        path.parent.name.upper() in ("LICENSES", "LICENCES") and path.suffix in ("", ".txt", ".md")
    )


def find_notices(root):
    for directory, children, files in os.walk(root):
        children[:] = [name for name in children if name not in (".git", ".hg", "target", "node_modules")]
        for name in files:
            path = Path(directory) / name
            if notice(path) and path.is_file() and path.suffix.lower() not in (".rs", ".py", ".c", ".h"):
                yield path


def store_notice(path, output):
    data = path.read_bytes()
    if not data or b"\0" in data:
        return None
    digest = hashlib.sha256(data).hexdigest()
    copy = output / "licenses" / (digest + ".txt")
    if not copy.exists():
        copy.write_bytes(data)
    return copy.relative_to(output).as_posix()


def standard_texts(expression, output):
    identifiers = set(re.findall(r"[A-Za-z0-9.+-]+", expression or "")) - {"AND", "OR", "WITH"}
    texts = {}
    for identifier in sorted(identifiers):
        bundled = Path(__file__).parent / "spdx" / (identifier + ".txt")
        debian = Path("/usr/share/common-licenses") / identifier
        texts[identifier] = store_notice(bundled if bundled.exists() else debian, output)
    return texts


def collect(output, logs):
    sources = {}
    for log in logs:
        for line in log.read_text().splitlines():
            message = json.loads(line)
            if message.get("reason") == "compiler-artifact":
                path = Path(message["manifest_path"])
                sources.setdefault((message["package_id"], path), set()).add(log.stem)

    checkout = Path(os.environ["GDS_SOURCE"]).resolve()
    directory = output / "licenses"
    directory.mkdir(exist_ok=True)
    inventory = []
    for (identifier, path), used_by in sorted(sources.items()):
        package = manifest(path)["package"]
        root = path.parent
        top, inherited = workspace(root)

        def field(name):
            value = package.get(name)
            if isinstance(value, dict) and value.get("workspace"):
                return inherited.get(name)
            return value

        files = set()
        if root.is_relative_to(checkout):
            source = root.relative_to(checkout).as_posix()
            files.add(checkout / "LICENSE")
            if root == checkout:
                files.update(find_notices(checkout / "assets"))
                files.update(find_notices(checkout / "src"))
        else:
            source = identifier
            files.update(find_notices(root))
            files.update(item for item in top.iterdir() if item.is_file() and notice(item))
        declared = field("license-file")
        if declared:
            base = top if isinstance(package.get("license-file"), dict) else root
            files.add((base / declared).resolve())

        texts = {}
        for item in sorted(files):
            stored = store_notice(item, output)
            if stored:
                relative = item.relative_to(top) if item.is_relative_to(top) else item.name
                texts[str(relative)] = stored
        declared_texts = {} if texts else standard_texts(field("license"), output)
        if not texts and not declared_texts:
            raise ValueError(f"No license declaration or notices for {identifier}")
        vcs = root / ".cargo_vcs_info.json"
        inventory.append({
            "name": package["name"], "version": field("version"), "source": source,
            "repository": field("repository"), "declared_license": field("license"),
            "authors": field("authors") or [],
            "published_from": json.loads(vcs.read_text()) if vcs.is_file() else None,
            "builds": sorted(used_by), "notices": texts, "standard_texts": declared_texts,
        })
    if not inventory or not all(any(log.stem in entry["builds"] for entry in inventory) for log in logs):
        raise ValueError("Missing Cargo artifacts in release inventory")
    (output / "third-party.json").write_text(json.dumps(inventory, indent=2, ensure_ascii=False) + "\n")


if __name__ == "__main__":
    collect(Path(sys.argv[1]), [Path(value) for value in sys.argv[2:]])
