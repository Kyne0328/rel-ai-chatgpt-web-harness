# Run one complete read-only MCP workflow

After building the Linux backend, run:

```sh
python3 rust-port/backend/tests/backend-workflow-smoke.py /path/to/relai-service
```

The test creates one disposable workspace with one explicitly granted Rust
file. In a single stdio process, Snapshot supplies the path to Search, Search
supplies the path and line to Read, and the returned line supplies the
symbol name to Inspect. Read and Inspect must agree on the source digest.
The test also checks that an ungranted neighbor isn't returned, local files
stay unchanged, and the service exits cleanly when stdin closes.

This is a positive test of one supported ordinary Linux workflow. It does
not verify a connector, release packaging, general repository access, or
full parity for the four MCP tool families.
