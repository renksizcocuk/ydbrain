# Security

YDBrain runs only on your computer. The window talks to its own engine, the agent server uses stdio, and nothing
uses the network while the program runs. Every path the program reads or writes must stay inside its own vaults
folder; links and junctions that lead out of it are refused.

## Reporting a problem

Please report a security problem privately through the repository's **Security › Report a vulnerability** page
rather than in a public issue. Describe what you did, what happened and the version
(`ydbrain-cli.exe --version`). You will get an answer as soon as the report has been read.

## Supported versions

Only the latest release receives fixes.
