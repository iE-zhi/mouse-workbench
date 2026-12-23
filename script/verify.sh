#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."

# 第一阶段：核对源码、前端和原生／浏览器样本分析器。
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
node --check web/app.js
node --check web/input-status.js
node --test test-fixtures/input/*.test.cjs
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings

# 第二阶段：核对最新应用包；不打开图形界面或启动输入引擎。
case "${1:-}" in
  --build) ./script/build_and_run.sh --build-only ;;
  "") ;;
  *) printf 'Usage: %s [--build]\n' "$0" >&2; exit 2 ;;
esac
app='dist/Mouse Workbench.app'
codesign --verify --strict "$app"
binary="$app/Contents/MacOS/mouse-workbench"
file -b "$binary" | grep -q 'arm64'
python3 - "$binary" <<'PY'
import json
from pathlib import Path
import subprocess
import sys
import tempfile

binary = sys.argv[1]
with tempfile.TemporaryDirectory(prefix="mouse-workbench-check-") as directory:
    fixture = Path(directory) / "only-test.json"
    fixture.write_text('{"theme":"dark"}\n', encoding="utf-8")
    original = fixture.read_bytes()
    check = subprocess.run(
        [binary, "--self-check", "--config", str(fixture)],
        capture_output=True, text=True, check=True, timeout=15,
    )
    observation = json.loads(check.stdout)
    assert observation["arch"] == "aarch64"
    assert observation["temporary_config_checked"] is True
    assert observation["input_engine_started"] is False
    assert fixture.read_bytes() == original
    missing = subprocess.run(
        [binary, "--self-check", "--config", str(fixture.with_name("absent.json"))],
        capture_output=True, text=True, timeout=15,
    )
    assert missing.returncode == 2
    preview_config = Path(directory) / "preview.json"
    profile = "local.mouse-workbench.input-probe"
    preview_config.write_text(json.dumps({
        "global": {"speed": 3},
        "profiles": {profile: {"inherit_scroll": True, "speed": 2},
                     "local.bypass": {"inherit_scroll": True, "bypass_scroll": True}},
    }), encoding="utf-8")
    preview_bytes = preview_config.read_bytes()
    def preview(bundle, x="0", y="1"):
        return subprocess.run(
            [binary, "--wheel-preview", str(preview_config), bundle, x, y, "0"],
            capture_output=True, text=True, timeout=15,
        )
    assert json.loads(preview(profile).stdout) == {"kind":"lines","x":0,"y":3,"consumed":0}
    assert json.loads(preview("local.bypass").stdout) == {"kind":"preserve","consumed":0}
    assert preview("local.absent").returncode == 2
    assert preview("-", x="1").returncode == 2
    assert preview_config.read_bytes() == preview_bytes
    print(json.dumps(observation, ensure_ascii=False))
print("Software and package checks passed. Physical/reference parity was not tested.")
PY
