# Logical snapshot restore verification

The fact vaults, code indexes and history stores are separate Relate files.
Restore an archive in a private directory and retain the original snapshot
and its recorded hash. Check archive authentication and every expected
member's SHA-256 before opening a restored database. The following tool
adds a logical comparison that also works after native repacking.

```sh
cargo build --locked --release --example snapshot_digest
target/release/examples/snapshot_digest /path/to/source.rl /path/to/restored.rl
```

The command succeeds when both logical manifests match. It exits nonzero
on a mismatch, unreadable graph, unsupported property type or malformed
identity. With one argument it emits that file's manifest for later
comparison. Keep the reference manifest with the corresponding immutable
snapshot. A reference generated from the restored file itself cannot
establish equivalence to a lost source. No text, individual fact, identifier,
vector coordinate or raw graph row is emitted.

## Manifest coverage

The versioned manifest has a row count and SHA-256 per sorted node-label set
and per directed relationship type. Property-map keys and node-label order
are canonicalized. Lists retain order, values retain their types and
integer/float bits, and native FLOAT32 embedding coordinates are hashed
exactly. The relationship digest binds the directed source and target
content identities, relationship type and all relationship properties.
Sorted row digests preserve multiplicity while ignoring physical node IDs
and storage order. These rules cover current facts, previous versions,
things, typed relation statements, code properties and vector fingerprints,
communities, source history and authoritative issue observations. A fact's
anonymous `Past` nodes may have equal content; each must have exactly one
owning fact via `REPLACED`. Other indistinguishable logical nodes are
rejected. Unknown property types require an explicit manifest format change.

The reader uses one read-only transaction and bounded Relate batches. It
retains fixed-size row digests and identity maps for sorting and relationship
resolution. The manifest covers graph contents, including timestamps; a
legitimate source update or a changed storage schema may change it. Search
index configuration and retrieval behavior require separate checks. The
manifest is an equality check, not a repair or general graph-isomorphism
algorithm.

## Rehearsal

1. Retrieve the saved archive and verify its ciphertext and decrypted member
   hashes. Extract into a new private directory.
2. Compare each database with its exact archived source or previously saved
   logical manifest. A newer live generation has its own reference.
3. Run the current reader on the restored copy. Check fact topics, exact
   facts, historical search and relations; code source markers and known
   history records. Check model identity, vector coverage and indexed Git
   stamps for code graphs.
4. Before a storage-engine upgrade, retain an immutable reference and compare
   its native repacked or migrated copy. Run the same application queries
   on that copy. For a fact upgrade, a disposable clone supports a write,
   correction, historical search and removal rehearsal; the original
   logical manifest must match again after removal.
5. Keep the report and verified reference. Remove transient decrypted test
   files after verification. Only replace a production file during an
   authorized recovery or upgrade.

The verifier is an offline executable. It adds no dependencies, scheduled
jobs, model calls or read-path overhead to the live services. Byte hashes
remain the fast integrity gate for transfers. The logical comparison handles
stores with different physical layouts and same-count data changes.

## Actual restore rehearsal (22 December 2026)

Five encrypted Home Cloud archives (298.95 MB ciphertext) were downloaded
and authenticated. All 28 listed payload members matched the recorded local
members. Twelve Relate database generations were compared to their immutable
sources: 263,892 nodes and 433,486 relationships across the set, with every
logical group matching. Nine primary recovery stores were natively repacked
and their complete logical digests matched. The recovered fact stores held
596 current facts and 21 prior versions. The three recovered project graphs
held 59,541 strict code vectors and 934 summary vectors, with zero missing or
other-model vectors. Four repository stamps were older than the live HEADs.

The count-only baseline and candidate were applied to both sides of each of
the 12 database pairs with an optimized build. Count scans consumed 10.05 s
wall, 9.44 s CPU and up to 1,073 MB RSS. The logical scans used 15.76 s wall,
16.07 s CPU and up to 1,208 MB RSS. All 12 exact file-hash pairs matched in
0.68 s total. This is an offline integrity cost, with no model calls. Native
repacking of nine stores took 7.39 s total. Three repacked fact files had
changed byte layouts and identical logical contents.

All 18 fact-query payloads matched across the installed reader, restored
archives and current reader on repacked copies. Each recovered vault passed
an isolated write, correction, history search and removal cycle with its
original logical digest recovered. Six code-source probes and three exact
history probes passed on the preceding and current reader. The current
reader's complete payloads matched between restored and repacked stores.
All three code migration no-ops preserved both database files, and all 18
recovered doctor checks passed. The three new regression tests detect
same-count fact/history edits, reversed relations, changed native vector
coordinates and shared/orphaned identical previous versions.
