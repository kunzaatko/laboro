## REMOVED Requirements

### Requirement: A one-time command SHALL carry cached enrichment to the new inputs
**Reason**: The migration from the 0.20 chunking has run on the libraries in use.
**Migration**: Upgrade through 0.21 and run `laboro index migrate` there first, or let the next sync request the missing answers.
