import os
import subprocess
import sys

import git
import pytest

COMMANDS = {
    'hourly': 'from hourly.cli.main import entry as run',
    'hourly-in': 'from hourly.cli.main import hourly_in as run',
    'hourly-out': 'from hourly.cli.main import hourly_out as run',
    'hourly-report': 'from hourly.cli.main import hourly_report as run',
    'hourly-timestamp': 'from hourly.timestamp import hourly_timestamp as run',
}


class Project:
    """A git repo to run hourly's commands in"""

    def __init__(self, path):
        self.path = path
        self.repo = git.Repo.init(path)
        with self.repo.config_writer() as config:
            config.set_value('user', 'name', 'Ada')
            config.set_value('user', 'email', 'ada@example.com')
        self.repo.index.commit('first commit')

    def run(self, command, *args, stdin = '', cwd = None, **env):
        code = "import sys; sys.argv[0] = {!r}; {}; run()".format(command, COMMANDS[command])
        result = subprocess.run(
            [sys.executable, '-c', code, *args],
            cwd = cwd or self.path, env = {**os.environ, **env}, input = stdin,
            capture_output = True, text = True)
        assert result.returncode == 0, result.stdout + result.stderr
        return result.stdout

    def config(self, text):
        (self.path / 'hourly.yaml').write_text(text)

    def messages(self):
        return [commit.message for commit in self.repo.iter_commits()][::-1]

    def commit(self, message, date):
        self.repo.index.commit(message, author_date = date, commit_date = date)


@pytest.fixture
def project(tmp_path):
    path = tmp_path / 'project'
    path.mkdir()
    return Project(path)
