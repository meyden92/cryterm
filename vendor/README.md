# Vendored dependencies

`Cargo.toml` puts these in the place of the published crates. They are as published, apart from
the lines whose comment begins with `CryTerm:`. `Cargo.toml` names no benchmark, because that is
left out.

## `russh-sftp` 4.0.0

A hostile Host can answer the request for the content of a folder with anything, and only the
crate itself sees that answer.

- `ReadDir::next` called itself for each `.` and `..`, so that enough of them overflowed the stack.
- `SftpSession::read_dir` collected names without end. It now fails after 256 MiB, which is well
  over a million files.

Drop this copy once a published version has both.
