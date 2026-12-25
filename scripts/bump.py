"""Set the next version: `python scripts/bump.py 0.13.0`.

Writes it to Cargo.toml and Cargo.lock and turns `## Unreleased` in CHANGELOG.md into
`## 0.13.0 - <today>`. Commit the result; once it is on main and CI is green, ci.yml tags
`v0.13.0` and release.yml publishes it.
"""
import datetime, pathlib, re, sys

root = pathlib.Path(__file__).resolve().parent.parent


def edit(name, pattern, replacement):
    path = root / name
    text, count = re.subn(pattern, replacement, path.read_text(encoding="utf-8"), count=1, flags=re.M)
    if count != 1:
        sys.exit(f"{name}: nothing matches {pattern!r}; no file was changed")
    return path, text


if len(sys.argv) != 2 or not re.fullmatch(r"\d+\.\d+\.\d+", sys.argv[1]):
    sys.exit("usage: python scripts/bump.py MAJOR.MINOR.PATCH")
version = sys.argv[1]
today = datetime.date.today().isoformat()
# All three are read before any is written, so a missing `## Unreleased` changes nothing.
edits = [
    edit("CHANGELOG.md", r"^## Unreleased[ \t]*$", f"## {version} - {today}"),
    edit("Cargo.toml", r'^version = "[^"]*"', f'version = "{version}"'),
    edit("Cargo.lock", r'(^name = "glint"\nversion = )"[^"]*"', rf'\g<1>"{version}"'),
]
for path, text in edits:
    path.write_text(text, encoding="utf-8", newline="\n")
print(f"glint {version}: Cargo.toml, Cargo.lock and CHANGELOG.md are set. Commit them and merge to main.")
