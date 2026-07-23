import json
import pathlib
import re


root = pathlib.Path(__file__).parents[1]
cargo = (root / "Cargo.toml").read_text()
match = re.search(r"\[workspace\.package\].*?\nversion = \"([^\"]+)\"", cargo, re.S)
if match is None:
    raise SystemExit("workspace version is missing")
expected = match.group(1)
python = (root / "sdks/python/pyproject.toml").read_text()
python_match = re.search(r"\[project\].*?\nversion = \"([^\"]+)\"", python, re.S)
node = json.loads((root / "sdks/typescript/package.json").read_text())
actual = {"rust": expected, "python": python_match.group(1) if python_match else None, "node": node["version"]}
for manifest in sorted((root / "sdks/typescript/npm").glob("*/package.json")):
    actual[f"node:{manifest.parent.name}"] = json.loads(manifest.read_text())["version"]
if len(set(actual.values())) != 1:
    raise SystemExit(f"SDK versions differ: {actual}")
print(f"Listen Config versions are synchronized at {expected}")
