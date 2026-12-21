# Security

Found a security problem in Tiephoid? Please report it **in private**, not in a public issue:

**support@tiephoid.com**

Please include:

- the Tiephoid version (shown beside the name in the title bar) and your system
- what happens, and the steps or the file that cause it
- what someone could do with it, if you know

Files that crash Tiephoid count too, since it reads every format with its own code.

## How uploading to YouTube is kept safe

The code is public, so nothing here relies on being secret:

- You sign in on Google's own page in your own browser. Tiephoid never sees your password.
- Google's answer comes back to an address on your PC only, open for a few minutes, and only the answer to that very
  sign-in is taken (a random `state`). It is useless without a second random value that never leaves Tiephoid (PKCE).
- Two permissions are asked for: upload videos, and see the channel's name. Tiephoid can't delete or change your videos.
- The lasting key is kept only in the system's key store (Windows Credential Manager, or the Secret Service on Linux),
  never in a project, a settings file or a log. Without a key store it is forgotten when Tiephoid closes.
- Connections use the system's own TLS, only to the two Google servers needed, with the certificate always checked.
- Unlinking deletes the key and tells Google to end the permission. You can also do that at
  [myaccount.google.com/permissions](https://myaccount.google.com/permissions).

A program already running on your PC as you could still read what you can read; no desktop program can prevent that.

## Fixes

Fixes go into the newest version. Tiephoid is made by one person, so there is no promised time for a reply, but
security problems come first. Please give time for a fix before making the problem public.
