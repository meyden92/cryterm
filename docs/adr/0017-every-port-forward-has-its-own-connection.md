# Every port forward has a connection of its own

A running **Port Forward** logs in to its **Host** itself, without a tab and without a shell. It shares that connection with nobody: not with a **Session**, and not with another Port Forward to the same Host. That way it does not end together with a tab, works on a Host that offers no shell, and starts, stops, fails and reconnects without touching anything else.

## Considered Options

- **Run on an open Session**: needs no second login and no other place for the questions of the Host, but the Port Forward would end with the tab, and a Session would have to be opened just for it.
- **One shared connection for each Host**: logs in once, but a break hits all its Port Forwards at once, although each has its own setting for whether it reconnects.

## Consequences

- A Host that wants a one-time code asks for one at every start, even if another Port Forward or a Session to it is connected already.

_Decided 2026-12-24 · meyden92_
