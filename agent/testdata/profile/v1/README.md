# Profile schema v1 samples

Every file here must keep reading the way its directory says, in every later version:

- `valid/`: reads with no warnings;
- `warns/`: reads, with at least one warning (keys a later version added, left out);
- `invalid/`: refused.

Samples are never deleted or edited. A new rule adds a new sample. The test is
`ai::providers::profile` (`schema_v1_samples`).
