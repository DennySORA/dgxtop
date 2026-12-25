# dgxtop contracts

The JSON Schemas here are the documents dgxtop reads and writes: the configuration, adapter
manifests, observations and observation batches over the adapter IPC, canonical samples and
display modules. The contract tests
(`tests/contracts`) hold every document dgxtop writes to them, parse every example in
`examples/` into its Rust type and write it back schema-valid, and check that the closed enum
sets of the schemas equal the Rust enums. Change a schema together with the Rust type it
describes.

| Schema | What dgxtop adds or retires | Decision |
|---|---|---|
| `config.schema.json` | `store.process_history_enabled`: whether the Process History is kept on disk, optional, unset following `store.archive_enabled` | D-80 |
| `config.schema.json` | Retired: `store.raw_candidate_seconds` is no longer required. A document that still has it stays valid and dgxtop ignores it; dgxtop never writes it | D-88 |
| `config.schema.json` | Retired: `store.max_query_scan_records` and `runtime.max_history_result_bytes` are no longer required. A document that still has them stays valid and dgxtop ignores them; dgxtop never writes them | D-90 |
| `config.schema.json` | Retired: `viewer.redline_threshold_percent` is no longer required. Level colors run from green at 0 % to red at 100 % (D-104), so no fill turns them red early. A document that still has it stays valid and dgxtop ignores it; dgxtop never writes it | D-105 |
| `config.schema.json` | `viewer.folded`: the panels folded away (the Overview's `disk` and `network`, the Overview History's and the GPU History's `history.*` panels); optional, absent meaning the default (`history.memory_pressure`), and an empty list says none. A saved `viewer.folded` may still name `history.gpu_temperature` and `history.power`, the panels each of those two tabs replaced: they are read and dropped | D-114, D-146, D-148 |

`examples/config.reference.json` is the configuration of the REF workload, the reference
benchmark. dgxtop's built-in defaults differ from it: the history archive is on (D-51) and
SIGKILL is allowed (D-71). It still carries the keys D-88, D-90 and D-105 retired, as an
earlier version wrote them.
