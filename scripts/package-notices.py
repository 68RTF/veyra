"""Install the project license and upstream notices for the Linux packages."""
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys


def run(*args):
    return subprocess.check_output(args, text=True).strip()


destination = Path(sys.argv[1])
destination.mkdir(parents=True, exist_ok=True)
shutil.copyfile("LICENSE", destination / "LICENSE")
host = re.search(r"^host: (.+)$", run("rustc", "-vV"), re.M).group(1)
metadata = json.loads(run("cargo", "metadata", "--locked", "--offline",
                          "--format-version=1", "--filter-platform", host))
notices = destination / "third-party"
for crate in metadata["packages"]:
    if not crate["source"]:
        continue
    root = Path(crate["manifest_path"]).parent
    target = notices / f'{crate["name"]}-{crate["version"]}'
    if crate["name"] in {"lofty", "lofty_attr", "ogg_pager"}:
        # These crates ship without the license files from their common workspace.
        root = Path("packaging/licenses/lofty-rs")
    files = [p for p in root.rglob("*") if p.is_file() and
             re.match(r"^(licen[cs]e|copying|copyright|notice|unlicense)([._-]|$)", p.name, re.I)]
    if not files:
        raise SystemExit(f"Missing license for {target.name}")
    for source in files:
        out = target / source.relative_to(root)
        out.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, out)

rust = Path(run("rustc", "--print", "sysroot")) / "share/doc/rust"
stdlib = notices / "rust-stdlib"
stdlib.mkdir(parents=True, exist_ok=True)
if rust.joinpath("licenses").is_dir():
    shutil.copytree(rust / "licenses", stdlib / "licenses", dirs_exist_ok=True)
    for notice in rust.glob("COPYRIGHT*.html"):
        shutil.copyfile(notice, stdlib / notice.name)
else:
    shutil.copytree("/usr/share/doc/rustc/licenses", stdlib / "licenses", dirs_exist_ok=True)
    shutil.copyfile("/usr/share/licenses/rust/COPYRIGHT-library.html.rustc",
                    stdlib / "COPYRIGHT-library.html")
