# Hourly in Rust

A port of [hourly](https://github.com/asherp/hourly), the time tracker for git projects. It reads the same commit
messages and `hourly.yaml`, and writes the same work log, so you can switch between this and the Python version in one
repo.

This is an early version, and [some parts are not ported yet](#what-is-ported).

It is one program with no Python to install, and a library (`hourly`) for other Rust programs to use. It runs your own
`git`, so your hooks and commit signing apply.

## Install

```console
cargo install hourly
```

Or, from the base of the hourly repo, `cargo install --path rust`.

This installs a command called `hourly`, like the Python version's. If you have both, the one that comes first in your
`PATH` runs.

## Use

| Rust | Python |
| --- | --- |
| `hourly in` | `hourly-in` |
| `hourly commit.message="my work"` | the same |
| `hourly out` | `hourly-out` |
| `hourly report` | `hourly-report` |
| `hourly timestamp` | `hourly-timestamp` |

Settings are given in the same way, as in `hourly report repo.start_date="Jan 1, 2020" report.filename=sheet`.

## What is ported

Clocking in and out, `T-30m` adjustments, the work log, and reports across branches, repos and people, including csv
files. With `timestamp.enabled`, clocking in and out makes
[OpenTimestamps](https://github.com/asherp/hourly#timestamps) proofs, with nothing more to install. Each version can
read and complete the other's proofs.

On hourly's own history the csv files are identical to the Python version's when run in UTC.

Not ported yet:

* plots (`vis` settings are ignored)
* `hourly report.timesheet=True`, earnings and invoices

## Differences

* Clocking in twice, or any other refusal, exits with an error code. The Python version exits with 0.
* An ordinary commit that mentions a clock, such as "fix the clock widget", doesn't change whether you are clocked in.
  Neither does a date range in `hourly.yaml`.
* A length of time that can't be read, such as `T-5` or `T-shirt`, is refused when you clock in or out. A report that
  finds one names the commit.
* Reports warn about shallow clones, clock-ins without a clock-out, and sessions that end before they start.
* Local times follow daylight saving time. The Python version uses today's offset for the whole year. Hours are the
  same, but a `start_date` or `end_date` can fall an hour earlier or later.
* `repo.ignore` uses the [regex crate](https://docs.rs/regex/latest/regex/#syntax), which has no look-around.

## Test

```console
cd rust
cargo test
```

To also compare reports and swap proofs with an installed Python version (`pip install "hourly[timestamps]"`):

```console
HOURLY_REPORT=$(which hourly-report) cargo test
```

`src/defaults.yaml` is a copy of `hourly/cli/conf/hourly.yaml`, and a test checks that they stay the same.

## Release

1. Set the new `version` in `rust/Cargo.toml`, run `cargo check` in `rust/` to update `Cargo.lock`, and merge `dev` into
   `master`.
2. Create a GitHub release on `master`, tagged `rust-` and that version, such as `rust-0.1.1`. Untick "Set as the latest
   release", so that the Python release stays the latest.

GitHub then runs the tests and publishes the crate to crates.io. Nothing is published if a test fails, or if the tag is
not on `master` or doesn't match the version. Tags without `rust-` are Python releases.
