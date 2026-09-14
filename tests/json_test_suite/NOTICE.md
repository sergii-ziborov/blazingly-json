# JSONTestSuite fixtures

`test_parsing/` is the parsing corpus from
[nst/JSONTestSuite](https://github.com/nst/JSONTestSuite), dedicated to the
public domain. Only that directory is vendored.

Policy used by this crate:

- `y_*` must parse as a complete `Value`
- `n_*` must be rejected
- `i_*` are implementation-defined; the locked lists in
  `tests/json_test_suite.rs` record this crate's choices. In short: reject
  invalid UTF-8, lone/incomplete surrogates, a UTF-8 BOM, nesting deeper than
  the default depth limit, and numbers that are not a finite JSON number.
