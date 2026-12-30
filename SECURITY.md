# Security

Flux runs on your console, serves files over FTP when you turn that on, downloads
programs and replaces itself when you say yes. If you find a way to make it do
something you did not ask for, please say so, but **not in a public issue**:
open a [private security advisory](../../security/advisories/new) instead.

Worth reporting:

- the updater accepting a program that does not match its published checksum;
- the FTP server damaging, or showing files outside what it was told to share;
- a token or password leaving the console, or ending up in a log;
- an unpacker (zip, 7z, XEX) that can be made to write outside its folder.

Flux's FTP server asks for a password, `xboxftp` by default: change it under
Settings before you turn it on on a network you do not trust.
