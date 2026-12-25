# dgxtop contracts

The JSON Schemas here describe canonical samples and display modules. The contract tests
(`tests/contracts`) hold what dgxtop produces to them, parse the examples in `examples/` into
their Rust types and check that the closed enum sets of the schemas equal the Rust enums. Change
a schema together with the Rust type it describes.
