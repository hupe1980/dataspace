# Security policy

dataspace will read messages sent by other parties. On any input, each of these is a bug;
please report it privately:

- a panic, a hang, or unbounded memory;
- a message accepted that the Dataspace Protocol refuses;
- a state transition the protocol does not allow.

The crate does not authenticate participants: identity and trust are the caller's.

## Reporting

Please report vulnerabilities privately through
[GitHub security advisories](https://github.com/hupe1980/dataspace/security/advisories/new)
rather than a public issue.

## Supported versions

Until 1.0, only the latest release receives fixes.
