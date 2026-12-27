# Security policy

## Supported versions

None. Ritsu is experimental and unpublished. Fixes go to the main branch only.
This section will list versions once there is a release.

## Report a vulnerability

Please report it in private and not in an issue, a pull request or a discussion.
Open the [Security tab](https://github.com/mkusaka/ritsu/security) of the
repository and choose **Report a vulnerability**. GitHub shows the report only to
you and the maintainers. If the button is missing, open an issue that asks for a
private channel and says nothing about the problem.

Useful details are the commit, the crate and its features, the platform, and a
program or input that shows the problem. One person maintains the project, so
there is no promised response time. You will be credited in the advisory unless
you do not want that.

## What counts

- Undefined behavior or a data race reachable from safe code
- Data of one client, task or connection that reaches another
- A remote peer that can crash a program, block it, or make it use memory, time
  or descriptors beyond the documented limits with the default configuration
- Input that Ritsu and a common HTTP or WebSocket implementation delimit
  differently, such as request smuggling
- TLS that accepts a peer it must reject, or data cut off without an error
- Credentials in Debug output, errors or logs that Ritsu is documented to hide
- A dependency with an advisory that affects Ritsu as it is used here

## What does not

- Limits that a program raised or removed itself
- A handler, future or destructor of the application that blocks its thread
- Panics caused by calls that are documented to panic
- The load and demonstration programs, unless the cause is in a library crate
- Experimental backends that are documented as such, except for undefined
  behavior

These are still bugs if they surprise you. Please open an ordinary issue.
