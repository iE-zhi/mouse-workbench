#!/usr/bin/env python3
"""只读记录验收包及采样窗口的构建身份；不启动应用。"""
import argparse
import hashlib
import json
import plistlib
import subprocess
import sys
from pathlib import Path


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True)


def snapshot(bundle):
    bundle = Path(bundle).resolve(strict=True)
    if bundle.suffix != ".app" or not bundle.is_dir():
        raise ValueError("需要指定 .app 包")
    run("/usr/bin/codesign", "--verify", "--strict", str(bundle))
    plist_path = bundle / "Contents" / "Info.plist"
    with plist_path.open("rb") as stream:
        info = plistlib.load(stream)
    name = info["CFBundleExecutable"]
    if not isinstance(name, str) or Path(name).name != name or name in ("", ".", ".."):
        raise ValueError("包的执行文件名称无效")
    binary = bundle / "Contents" / "MacOS" / name
    if not binary.resolve(strict=True).is_relative_to(bundle):
        raise ValueError("执行文件不在应用包内")
    signature = run("/usr/bin/codesign", "-dvvv", str(bundle)).stderr
    fields = {}
    for line in signature.splitlines():
        key, _, value = line.partition("=")
        if key in {"Identifier", "CDHash", "Signature", "TeamIdentifier", "Format"}:
            fields[key] = value
        elif key == "Authority":
            fields.setdefault(key, []).append(value)
    if fields.get("Identifier") != info["CFBundleIdentifier"] or not fields.get("CDHash"):
        raise ValueError("签名标识或 CDHash 不可核验")
    digest = hashlib.sha256()
    with binary.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return {
        "path": str(bundle),
        "bundleId": info["CFBundleIdentifier"],
        "version": info.get("CFBundleShortVersionString"),
        "build": info["CFBundleVersion"],
        "executableSha256": digest.hexdigest(),
        "signature": fields,
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", type=Path, help="核对三件构建是否仍与指定记录一致")
    for role in ("reference", "candidate", "probe"):
        parser.add_argument(f"--{role}", required=True)
    options = parser.parse_args()
    paths = {role: getattr(options, role) for role in ("reference", "candidate", "probe")}
    result = {"schema": 1, **{role: snapshot(path) for role, path in paths.items()}}
    if result["reference"]["build"] != "9171" or result["reference"]["bundleId"] != "com.naotanhaocan.BetterMouse":
        raise ValueError("原版必须是 BetterMouse build 9171")
    if result["candidate"]["bundleId"] != "local.mouse-workbench" or result["probe"]["bundleId"] != "local.mouse-workbench.input-probe":
        raise ValueError("复刻版或采样窗口的包标识错误")
    if options.check:
        previous = json.loads(options.check.read_text(encoding="utf8"))
        if previous != result:
            changes = [key for key, value in result.items() if previous.get(key) != value]
            raise ValueError("与记录不一致：" + "、".join(changes))
        print("三件构建与记录一致；此结果不证明样本来源或行为相同。")
    else:
        print(json.dumps(result, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as error:
        print(f"无法确认构建身份：{error}", file=sys.stderr)
        sys.exit(1)
