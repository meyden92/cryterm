# Variables in snippets are written in double square brackets

A variable in a snippet is written `[[name]]`, not `{{name}}` as in most tools. Snippets are shell commands, and Docker and other tools written in Go use double curly braces for their own output formats: in `docker inspect -f '{{range .Mounts}}{{.Source}}{{end}}'`, CryTerm would ask the user for a value for `end`. The shell itself gives `[[name]]` without spaces no meaning. Changing this later would mean rewriting the snippets in every vault, their history included.

## Considered Options

- **`{{name}}`**: familiar, but needs an exception for every word that Go templates use, or a way to escape them.
- **`${name}` or `$name`**: is what the shell uses for its own variables, so CryTerm could not tell which of them to ask for.
- **`<name>`**: common in manuals, but the shell reads it as redirections.

_Decided 2026-12-24 · meyden92_
