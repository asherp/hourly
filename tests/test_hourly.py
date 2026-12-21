from pathlib import Path

import pytest

from hourly import get_clocks, get_hours_worked, get_labor, get_work_commits

HOURLY_REPO = Path(__file__).parent.parent
LAST_COMMIT = '3da8f9c'  # so that new work on hourly doesn't change the expected hours
ERRANT_CLOCKS = ['d9ec537b36475b565df6b28d0cab6edc3a89f2da']


@pytest.fixture(scope = 'module')
def clocks():
    if not (HOURLY_REPO / '.git').exists() or (HOURLY_REPO / '.git' / 'shallow').exists():
        pytest.skip("needs hourly's full git history")
    work, _ = get_work_commits(HOURLY_REPO, branch = LAST_COMMIT)
    return get_clocks(work, errant_clocks = ERRANT_CLOCKS)


def test_hours_match_hourly_0_3(clocks):
    labor = get_labor(clocks, match_logs = False)
    assert len(labor) == 118
    assert get_hours_worked(labor) == pytest.approx(115.54, abs = 0.005)


def test_ignored_work_is_not_counted(clocks):
    labor = get_labor(clocks, ignore = 'pro bono', match_logs = False)
    assert len(labor) == 117
    assert not labor.LogIn.str.contains('pro bono').any()


def test_date_range(clocks):
    clocks = clocks[(clocks.index >= '2018-10-21') & (clocks.index <= '2019-03-10')]
    assert get_hours_worked(get_labor(clocks)) == pytest.approx(2.71, abs = 0.005)
