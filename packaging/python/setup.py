"""Fail closed when the skill source tree has not been staged into the package."""
from pathlib import Path

from setuptools import setup

ROOT = Path(__file__).resolve().parent
if not (ROOT / "dme_package" / "skill" / "SKILL.md").is_file():
    raise SystemExit(
        "dme_package/skill is missing: release artifacts must be created by "
        "scripts/package.py, which stages the launcher and the skill sources "
        "before building the wheel and source archive"
    )

setup()
