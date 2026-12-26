# Security policy

## Versions

Please include the affected Squo version and platform in a private report.
If it is safe to check, tell us whether the latest Windows x64 release is
affected. There is no published backport schedule for older versions.

## Reporting a vulnerability

**Keep vulnerability details out of public issues and pull requests.**
This includes crafted images, crash dumps, logs and reproduction steps.

1. Open the repository's **Security** tab on GitHub. If **Report a
   vulnerability** is available, use it to send a private report.
2. If that option is unavailable, open a public issue titled
   **Request for a private security contact**. Ask only how to reach the
   maintainer privately. Wait for a private channel before sharing details.

## What to include privately

- The output of `squo --version`, or the affected crate and revision.
- Your operating system, the affected command or API, and the impact.
- The smallest reproduction you can share safely. Remove personal paths,
  credentials and identifying image metadata unless essential to the report.

Please coordinate disclosure with the maintainer so a fix or workaround can
be shared with affected users.
