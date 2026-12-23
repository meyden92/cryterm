# Build our own client instead of adopting an existing one

CryTerm replaces a Termius subscription with a client whose data syncs through a server we host. Existing open-source clients cover parts of that, but the closest ones are young and depend on very few people. We build our own from established libraries, so that we know the code that handles our keys. The goal is a complete SSH client: daily use of Termius decides what comes first, not what is left out. The price is that maintenance, security updates included, rests on us alone.

## Considered Options

- **Adopt an existing client as it is**: works today, but its future depends on someone else.
- **Fork one**: keeps its features, but every upstream release has to be merged and reviewed.

_Decided 2026-12-22, scope clarified 2026-12-23 · meyden92_
