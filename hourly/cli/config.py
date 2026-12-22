"""Helpers for working with hourly's hydra configuration"""
import argparse
import os
import re
import sys

import git
from hydra.core.override_parser.overrides_parser import OverridesParser
from hydra.errors import HydraException
from omegaconf import OmegaConf

# hourly.yaml files written for older versions of hourly use ${env:NAME}
OmegaConf.register_new_resolver('env', lambda name: os.environ[name], replace = True)


def project_root():
    """The base of the git repo, or the current directory outside of one"""
    try:
        return git.Repo(search_parent_directories = True).working_tree_dir or '.'
    except git.InvalidGitRepositoryError:
        return '.'


# lets hydra write to the same .hourly folder from anywhere in the repo
OmegaConf.register_new_resolver('hourly_root', project_root, replace = True)


def ignore_outputs(root):
    """Keeps run logs out of git, without changing the project's own .gitignore"""
    outputs = os.path.join(root, '.hourly', 'outputs')
    ignore_file = os.path.join(outputs, '.gitignore')
    if os.path.isdir(outputs) and not os.path.exists(ignore_file):
        with open(ignore_file, 'w') as contents:
            contents.write('*\n')


def allow_hydra_help():
    """Lets hydra 1.3 start on Python 3.14 and later

    argparse now checks each help string as it is added, but hydra passes an
    object that is only turned into text when --hydra-help is printed.
    """
    check_help = getattr(argparse.ArgumentParser, '_check_help', None)
    if check_help is None:
        return

    def check_text_help(self, action):
        if action.help is None or isinstance(action.help, str):
            check_help(self, action)

    argparse.ArgumentParser._check_help = check_text_help


if sys.version_info >= (3, 14):
    allow_hydra_help()


def has_value(cfg, key):
    """True if key is in the config and is not null or missing"""
    return key in cfg and cfg[key] is not None


def to_yaml(cfg, resolve = False):
    return OmegaConf.to_yaml(cfg, resolve = resolve)


def normalize_frequency(frequency):
    """Upper case day, week and month units: pandas no longer accepts '1 d'"""
    return re.sub(r'\b(\d*\s*)([dwm])$', lambda m: m.group(1) + m.group(2).upper(), frequency)


def quote_overrides(argv):
    """Quotes, in place, command line values that hydra would misread

    Hydra gives commas, quotes and other punctuation a special meaning, but
    people type commit messages and dates without thinking of that:

        hourly commit.message="fix login, again"
        hourly-report repo.start_date="Jan 1, 2020"
    """
    parser = OverridesParser.create()
    for i, arg in enumerate(argv):
        if i == 0 or arg.startswith('-') or '=' not in arg:
            continue
        key, value = arg.split('=', 1)
        try:
            override = parser.parse_override(arg)
            readable = not override.is_sweep_override()
            if key == 'commit.message':
                # a message such as "123" or "null" is still text
                readable = readable and isinstance(override.value(), str)
        except HydraException:
            readable = False
        if not readable:
            argv[i] = "{}={}".format(key, quote(value))


def quote(value):
    """Quotes a value using hydra's rules: backslashes only escape before a quote"""
    value = re.sub(r"(\\*)'", lambda m: m.group(1)*2 + "\\'", value)
    value = re.sub(r"(\\+)$", lambda m: m.group(1)*2, value)
    return "'{}'".format(value)
