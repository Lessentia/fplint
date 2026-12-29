# Fplint

**Would your new test have caught the bug?** Fplint runs the changed Rust tests against the old code and your patch. See which test failed before the fix, where it failed and whether it passes now.

[Try the example](https://matrix6892.github.io/quiet-latch/fplint.html) · [Review a patch](#review-your-own-change) · [Trace callers](#explore-the-code) · [Evidence and limits](#what-the-benchmark-found)

## Two green patches

The store gives a discount from 10 items. You fix the comparison from `qty > 10` to `qty >= 10`. Both tests below pass on the fix. Only one catches the original mistake.

| Test | Old code | Patch | Fplint verdict |
| --- | --- | --- | --- |
| 12 items qualify | Pass | Pass | `unchanged-behavior` |
| 10 items qualify | Fail | Pass | `confirmed-regression` |

<details>
<summary>Reproduce both results locally</summary>

Run this from a clone of Fplint with Python 3, Cargo and Git installed.

```sh
python3 eval/demo/run.py
```

The script builds Fplint and checks both patches against the same commit in a temporary repository. On Windows use `py -3 eval/demo/run.py`. Ordinary review accepts either patch. With `--require-regression`, only the test at 10 satisfies the policy.

</details>

## Review your own change

With Cargo and Git installed, run `cargo install --path . --locked`. Then choose a command in a trusted Rust repository. Review can execute project builds and tests. No project configuration is required.

```sh
fplint review HEAD                              # working tree against HEAD
fplint review HEAD --staged                     # index against HEAD
fplint review main..fix                         # two committed revisions
fplint review --merge-base main --format json   # branch CI, from the common ancestor
```

Review records the base SHA and overlays the candidate's test code and declared test inputs onto that revision. If a fixture lives outside the test tree, declare it with `--test-input PATH`. The report lists what was overlaid. A confirmed result links a test to a difference between revisions. Use the reported assertion or production panic location to inspect the cause.

A test that passes on both snapshots yields `unchanged-behavior`, a normal result for a refactor. A base build failure or ambiguous fixture can yield `inconclusive`. Diverging observed results can yield `flaky`. Exit 0 means the review completed without a blocking finding, 1 means a policy or candidate failure, and 2 means review could not complete. Test-edit policies such as `--block-test-edit deleted` are optional.

For custom assertion messages, review checks the panic location against the test source. For changed test macros it compares Cargo's test lists on the original base, the base with candidate tests, and the candidate. An existing generated test must also pass twice on the original base before it can prove a regression. JSON rows include an `observation` object with the target, discovery method, and per-run outcomes. An ambiguous macro expansion or panic site can remain inconclusive even when both base runs failed.

Review checks standard assertions in the named test. It can also recognize a standard assertion diagnostic in a test helper in another module or file within the snapshot. An assertion inside a different `#[test]` cannot serve as helper evidence. For a panic reported at a macro invocation, review requires a visible local generator with one direct assertion and a standard assertion diagnostic. It cannot resolve arbitrary macro expansions or caller tracking. Multiple panic headers, including a caught panic before another failure, leave the cause inconclusive. A missing API on the base is a build failure and supplies no evidence of changed runtime behavior.

The stricter checks can leave a local helper macro such as `check!()` inside a test or a qualified third-party assertion such as `pretty_assertions::assert_eq!` inconclusive. A wrong panic message in a `#[should_panic(expected = "...")]` test is also inconclusive. A setup error could produce that mismatch.

Changing an item-level macro in test code can trigger an extra clean-base build even when it generates no tests. If review cannot attribute a listed test to the changed invocation, it reports an inconclusive `<macro>` row. This can happen when the macro generates a nested module or a new binary or workspace member has no comparable base target. For a single owning target, the JSON observation distinguishes a failed base build or timeout from a test that was never run.

## Explore the code

```sh
fplint map src
fplint graph SYMBOL --full
fplint context src/lib.rs:42
```

The graph indexes source-level calls. `NO-DETECTED-IO` describes the effects the graph could observe. `UNKNOWN` identifies an unresolved call, which can coexist with a known effect. Compact output folds low-signal unresolved names into a count. JSON retains the calls and their locations. A `[PURE-DIR heuristic]` label in the map describes directory policy.

## Optional project checks

```sh
rustup component add clippy
fplint init                       # install fplint.toml and clippy.toml
fplint init --boundaries          # also scaffold compiler-enforced pure-crate boundaries
fplint --no-clippy src/domain.rs   # fast source check; coverage is partial
fplint check                      # full check with Clippy
fplint doctor                     # inspect policy, [workspace.lints]/forbid boundaries, and toolchain
```

Set `pure_crates` in `fplint.toml` to name crates that should stay free of side effects. Fplint checks dependencies and reports whether compiler and Clippy rules enforce the boundary or only a directory convention suggests it. Use `pure_crate_allowlist` for explicit exceptions.

To report long iterator chains, choose `--profile strict` or set `long-chain = "advice"` or `"error"` under `[rules]` in `fplint.toml`.

For teams tracking public signature drift, `fplint seal` records signatures and `fplint seal --check` checks them. `fplint obligations` finds unfinished bodies. For mutation evidence, run `fplint verify --counterfactual --mutate`. Measurements and reproduction commands are in [METRICS.md](docs/METRICS.md).

## What the benchmark found

In the [Stage 3 study of public Rust patches](eval/bc_pilot/REPORT_RUN3_REALWORLD.md), the reviewer missed a valid test generated by a macro. In another case, an agent replaced an ambiguous panic with a direct assertion after reading the review. Possible prior exposure to the fixes and problems with the test harness left **insufficient evidence to claim fewer defects**.

If a test is missing from the report, check how it is declared. A confirmed difference still needs a reviewer to decide whether the assertion captures the intended behavior.

[Quiet Latch](https://matrix6892.github.io/quiet-latch/) · [Changelog](CHANGELOG.md)

## License

Fplint 0.9.2 is source-available under the [Quiet Latch Source-Available Non-Commercial License (No Code Reuse)](LICENSE). You may read the source and build and run unmodified copies for non-commercial use. Code reuse and redistribution are prohibited. Commercial use requires a paid license.
