import sys

import pytest
from hydra.core.override_parser.overrides_parser import OverridesParser

from hourly.cli.config import quote_overrides

SESSIONS = [
    ('clock-in', '2026-01-05T09:00:00+0000'),
    ('clock-out', '2026-01-05T11:00:00+0000'),
    ('clock-in: pro bono', '2026-01-06T09:00:00+0000'),
    ('clock-out: pro bono', '2026-01-06T10:00:00+0000'),
    ('clock-in: T-30m', '2026-02-02T09:00:00+0000'),
    ('clock-out', '2026-02-02T10:00:00+0000'),
]

WAGE = """
compensation:
  - name: Ada
    email: ada@example.com
    wage:
      usd: 10
"""


@pytest.fixture
def worked(project):
    for message, date in SESSIONS:
        project.commit(message, date)
    return project


def test_work_session(project):
    project.run('hourly-in')
    assert 'You are still clocked in' in project.run('hourly-in')
    project.run('hourly', 'commit.message=fix login, again')
    project.run('hourly-out', 'commit.message=done')
    assert 'You already clocked out' in project.run('hourly-out')

    assert project.messages() == ['first commit', 'clock-in', 'fix login, again', 'clock-out: done']
    log = (project.path / 'WorkLog.md').read_text()
    assert '* fix login, again\n' in log
    assert log.index('clock-out: done') < log.index('clock-in')


@pytest.mark.parametrize('message', [
    'fix login, again',
    "it's fixed: closes #12",
    'say "hi" to {everyone}',
    'C:\\temp\\',
    "a \\' b",
    '123',
    'null',
    '[a, b]',
    '$HOME ${repo} = 1',
])
def test_commit_messages_are_kept_as_typed(message):
    argv = ['hourly', 'commit.message=' + message]
    quote_overrides(argv)
    assert OverridesParser.create().parse_override(argv[1]).value() == message


def test_ordinary_overrides_are_left_alone():
    argv = ['hourly', '--help', 'vis=null', 'invoice=stripe', 'commit.identity=[name,email]', 'repo.start_date=2020-01-01']
    before = list(argv)
    quote_overrides(argv)
    assert argv == before


@pytest.mark.parametrize('args, expected', [
    ([], '3 sessions, 0 days 04:30:00, 4.50 hours worked'),
    (['repo.ignore=pro bono'], '2 sessions, 0 days 03:30:00, 3.50 hours worked'),
    (['repo.start_date=Jan 6, 2026', 'repo.end_date=Jan 20, 2026'], '1 sessions, 0 days 01:00:00, 1.00 hours worked'),
    (['report.grouping=[repo]', 'repo.name=[a,b]'], 'b: 3 sessions, 0 days 02:15:00, 2.25 hours worked'),
    (['commit.identity=[email]'], '4.50 hours worked'),
])
def test_report(worked, args, expected):
    assert expected in worked.run('hourly-report', 'vis=null', *args, TZ = 'UTC')


@pytest.mark.parametrize('frequency', ['1 d', '7 D', '1 h'])
def test_report_writes_a_plot(worked, frequency):
    worked.run('hourly-report', 'vis.plotly.plot.auto_open=False', 'vis.frequency=' + frequency)
    assert 'hours per ' + frequency in (worked.path / 'hourly-work.html').read_text()


def test_plot_options_from_older_versions(worked):
    worked.config("vis:\n  plotly:\n    plot:\n      show_link: False\n      auto_open: False\n      output_type: div\n")
    worked.run('hourly-report')
    assert (worked.path / 'hourly-work.html').read_text().startswith('<div')


def test_report_saves_csv(worked):
    worked.run('hourly-report', 'vis=null', 'report.filename=sheet', TZ = 'UTC')
    assert (worked.path / 'sheet-total-20260105-090000_to_20260202-100000.csv').exists()


def test_command_line_beats_override_file(worked):
    worked.config("repo:\n  ignore: pro bono\n")
    assert '2 sessions' in worked.run('hourly-report', 'vis=null')
    assert '3 sessions' in worked.run('hourly-report', 'vis=null', 'repo.ignore=null')


@pytest.mark.parametrize('identity', ['[name,email]', '[email]'])
def test_timesheet_earnings(worked, identity):
    worked.config(WAGE)
    output = worked.run('hourly', 'report.timesheet=True', 'vis=null', 'commit.identity=' + identity)
    assert 'usd    45.0' in output


def test_help(project):
    assert 'invoice: btcpay, stripe' in project.run('hourly', '--help')


def test_stripe_invoice(worked, tmp_path):
    fake = tmp_path / 'fake'
    fake.mkdir()
    (fake / 'stripe.py').write_text("""
class Sent(dict):
    def send_invoice(self): return dict(self)
class Customer:
    create = staticmethod(lambda **k: dict(k, id = 'cus_1'))
class InvoiceItem:
    create = staticmethod(lambda **k: print('ITEM', k['customer'], k['currency'], k['amount']))
class Invoice:
    create = staticmethod(lambda **k: Sent(customer_email = 'client@example.com', hosted_invoice_url = 'https://pay'))
""")
    worked.config(WAGE)
    output = worked.run(
        'hourly', 'invoice=stripe', 'report.timesheet=True', 'vis=null',
        'invoice.stripe.customer.email=client@example.com',
        stdin = 'usd\nyes\n', STRIPE_API_SECRET_KEY = 'secret', PYTHONPATH = str(fake))
    assert 'ITEM cus_1 usd 4500' in output
    assert 'Invoice may be paid at https://pay' in output


def test_btcpay_invoice(worked, tmp_path):
    fake = tmp_path / 'fake'
    fake.mkdir()
    (fake / 'btcpay.py').write_text("""
class BTCPayClient:
    def __init__(self, **k): print('CLIENT', k)
    def create_invoice(self, invoice):
        print('INVOICE', invoice['currency'], invoice['price'])
        return dict(url = 'https://pay')
""")
    # settings from hourly.yaml, in the syntax used by older versions
    worked.config(WAGE + "invoice:\n  btcpay:\n    host: ${env:MY_HOST}\n")
    output = worked.run(
        'hourly', 'invoice=btcpay', 'report.timesheet=True', 'vis=null', 'invoice.btcpay.invoice.currency=usd',
        stdin = 'yes\n', MY_HOST = 'https://my.host', BTCPAYSERVER_MERCHANT = 'token', PYTHONPATH = str(fake))
    assert "'host': 'https://my.host'" in output
    assert 'INVOICE usd 45.0' in output


def test_run_logs_stay_out_of_git(project):
    subfolder = project.path / 'src'
    subfolder.mkdir()
    old = project.path / 'hourly-outputs' / 'old.log'
    old.parent.mkdir()
    old.write_text('from hourly 0.3')

    project.run('hourly-in', cwd = subfolder)

    assert list((project.path / '.hourly' / 'outputs').glob('*/*/*.log'))
    assert not list(subfolder.iterdir())
    assert old.exists()
    assert project.repo.untracked_files == ['hourly-outputs/old.log']


def test_proofs_are_not_ignored_with_the_logs(project):
    project.run('hourly-in')
    assert project.repo.ignored('.hourly/outputs/x.log')
    assert not project.repo.ignored('.hourly/timestamps/x.ots')


def test_report_in_a_fresh_clone(worked, tmp_path):
    """only the default branch has a local copy in a fresh clone"""
    worked.repo.git.branch('-M', 'master')
    worked.repo.git.checkout('-b', 'dev')
    worked.commit('clock-in', '2026-03-02T09:00:00+0000')
    worked.commit('clock-out', '2026-03-02T10:00:00+0000')
    clone = worked.repo.clone(tmp_path / 'clone')
    assert [branch.name for branch in clone.branches] == ['dev']

    # shared commits are counted once
    output = worked.run('hourly-report', 'vis=null', 'repo.branch=[master,dev]', 'report.grouping=[repo]', cwd = clone.working_tree_dir)
    assert '4 sessions, 0 days 05:30:00, 5.50 hours worked' in output


def test_unknown_branch(worked):
    with pytest.raises(AssertionError, match = 'no branch called nope'):
        worked.run('hourly-report', 'vis=null', 'repo.branch=nope')
