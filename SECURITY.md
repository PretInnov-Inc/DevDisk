# Security

Please do not open a public issue for a security problem, or if DevDisk removed, or offered to
remove, something it should not have.

Write to [pretinnovofficial@gmail.com](mailto:pretinnovofficial@gmail.com?subject=DevDisk%20security)
with what happened, the DevDisk and macOS versions, and the steps to repeat it if you know
them. Leave out passwords, API keys and private files.

DevDisk is at an early stage: fixes go into the newest version on `main` only.

## Known limit

Builds are not signed with an Apple Developer ID yet. For tasks that need an administrator,
DevDisk asks macOS to run its own program with administrator rights. It refuses if another
account could have replaced that program, but software already running under your own account
could still do so. A signed helper that closes this gap needs a Developer ID.
