# A confirmed host key belongs to an address and the way to it

CryTerm remembers a confirmed host key for the address, the port and the **Jump Host** through which the address was reached, not for address and port alone. Private addresses repeat: `10.0.0.5` behind one Jump Host is a different machine than `10.0.0.5` behind another. With address and port alone, the second one would look like a replaced Host and be refused, and forgetting the key would only move the problem to the first.

## Considered Options

- **Address and port**, as OpenSSH does: asks less often, but raises a false alarm for repeated addresses, and false alarms teach the user to ignore real ones.
- **The single Host entry**: also tells repeated addresses apart, but leaves nowhere to keep the key of a connection made without a saved Host.

## Consequences

- A machine reached both directly and through a Jump Host, or through a different one than before, is asked about once for each way.

_Decided 2026-12-23 · meyden92_
