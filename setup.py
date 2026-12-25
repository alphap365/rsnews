"""Build helper: platform-tagged wheel carrying the bundled rsnews binary.

Set RSNEWS_PLATFORM_TAG (e.g. win_amd64, manylinux_2_28_x86_64,
macosx_11_0_arm64) to stamp the wheel for the platform whose binary was
copied into python/rsnews/_bin/ before building (see scripts/build_wheel.py).
"""

import os

from setuptools import setup

try:
    from setuptools.command.bdist_wheel import bdist_wheel as _bdist_wheel
except ImportError:  # setuptools < 70 fallback
    from wheel.bdist_wheel import bdist_wheel as _bdist_wheel


class bdist_wheel(_bdist_wheel):
    root_is_pure_lib = False

    def initialize_options(self):
        super().initialize_options()
        self.root_is_pure_lib = False

    def get_tag(self):
        plat = os.environ.get("RSNEWS_PLATFORM_TAG")
        if plat:
            return ("py3", "none", plat)
        return super().get_tag()


setup(cmdclass={"bdist_wheel": bdist_wheel})
