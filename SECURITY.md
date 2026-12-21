# Security policy

## Supported versions

ParaWorld Editor is in early development. Only the latest commit on the main branch gets fixes.

## Reporting a vulnerability

Please **do not** open a public issue for a security problem.

Use GitHub's private reporting: open the **Security** tab of the repository and choose **Report a vulnerability**.
Say what you found, how to reproduce it, and what could go wrong. We aim to answer within a week.

## What counts

The editor reads game archives and files that may come from other people. Reports are welcome about:

* crashes, hangs or memory problems when reading a crafted `.area`, `.m3`, `.i3`, `.tbl` or archive file
* writing outside the chosen game folder (path problems)
* anything that runs code or sends data without you asking

The editor sends no data to the internet. It only talks to a test server on your own computer (`127.0.0.1`) when you use the teleport and Play features. Reports about the game client, game servers or the game itself belong to their own projects.
