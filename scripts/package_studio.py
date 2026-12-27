"""Build, smoke-test and bundle native Studio and CLI binaries for review."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
WEB = ROOT / "crates/studio/frontend"
DIST = ROOT / "dist"


def run(*args, cwd=ROOT, **kwargs):
    subprocess.run(args, cwd=cwd, check=True, **kwargs)


def package():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", action="store_true", help="use committed web assets and cached Rust dependencies")
    args = parser.parse_args()
    host = next(line.split()[1] for line in subprocess.check_output(
        ["rustc", "-vV"], text=True).splitlines() if line.startswith("host:"))
    if not args.offline:
        run("pnpm", "install", "--frozen-lockfile", cwd=WEB)
        run("pnpm", "check", cwd=WEB)
    env = dict(os.environ, CARGO_PROFILE_RELEASE_STRIP="symbols")
    run("cargo", "build", "--release", "--locked", "-p", "x-app", "-p", "x-studio",
        *(["--offline"] if args.offline else []), env=env)
    build = ROOT / os.environ.get("CARGO_TARGET_DIR", "target") / "release"
    commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    name = "x-kernel-" + host
    DIST.mkdir(exist_ok=True)
    output = DIST / (name + ".tar.gz")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) / name
        folder.mkdir()
        for program in ["x-studio", "x-app"]:
            shutil.copy2(build / program, folder)
        for name_in_repo in ("profiles/deepseek.json", "profiles/team.json",
                             "fixtures/skills/summary/SKILL.md", "README.md", "docs/runtime.md"):
            dest = folder / name_in_repo
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / name_in_repo, dest)
        shutil.copy2(ROOT / "crates/studio/web/licenses.txt", folder)
        (folder / "README.txt").write_text(f"""x-kernel Studio · {host}
版本 {commit}

解压后在这个目录的终端执行 ./x-studio --demo
也可在 macOS 双击 Studio.command，程序未做 Apple 公证。
打开终端显示的完整 127.0.0.1 链接，临时令牌不要分享。
发送一个任务，观察流式预览。查看 Agent 和工具调用，完成后点击「从这里分支」。
本地演示使用模拟模型和两个真实调度的工作成员。Ctrl+C 正常退出时删除演示数据。

网页配置模型可运行 ./x-studio --setup，进入「模型设置」。密钥仅驻留内存，退出后需再次输入。
后台运行 ./x-studio start，使用 ./x-studio open 找回地址，./x-studio stop 退出。
团队工作台 ./x-studio profiles/team.json "$HOME/.x-kernel/team" --session-tools
默认模型指向本机 8080。可在网页添加并选择支持工具的模型，测试连接和发送任务可能计费。
团队示例允许读取包内的 README.md 和 docs/runtime.md。
DeepSeek 快捷模式先在终端设置 DEEPSEEK_API_KEY，再执行 ./x-studio --deepseek
会实际调用模型，可能产生费用。默认在当前目录 .runs/studio 保存数据。
自定义配置使用 ./x-studio PROFILE [DIRECTORY] [PORT]，读取 X_KERNEL_API_KEY。
命令行工具可用 ./x-app --help 查看，示例预检为 ./x-app check profiles/deepseek.json
""", encoding="utf-8")
        if "apple" in host:
            launcher = folder / "Studio.command"
            launcher.write_text('#!/bin/zsh\nset -eu\ncd "${0:A:h}"\nexec ./x-studio --demo\n')
            launcher.chmod(0o755)
            setup = folder / "Setup.command"
            setup.write_text('#!/bin/zsh\nset -eu\ncd "${0:A:h}"\nexec ./x-studio --setup\n')
            setup.chmod(0o755)
        run("./x-app", "check", "profiles/deepseek.json", cwd=folder)
        with tarfile.open(output, "w:gz") as archive:
            archive.add(folder, arcname=name)
        # Extract our own archive into a clean folder and test the actual packaged binary.
        extracted = Path(temp) / "verify"
        extracted.mkdir()
        run("tar", "-xzf", output, "-C", extracted)
        run(sys.executable, ROOT / "scripts/accept_studio.py", extracted / name / "x-studio", cwd=extracted)
        run(sys.executable, ROOT / "scripts/studio_teams.py", extracted / name / "x-studio", cwd=extracted)
    digest = hashlib.sha256(output.read_bytes()).hexdigest()
    (DIST / (output.name + ".sha256")).write_text(f"{digest}  {output.name}\n")
    print(output, digest)


if __name__ == "__main__":
    package()
