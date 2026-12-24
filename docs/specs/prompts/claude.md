No person takes part in this session, so run commands in the foreground. Run a
command in the background only while you have other work to do concurrently,
such as driving a server that the command starts.

While work runs in the background—including a command moved there at its
timeout—and you have no other work to do, do not end your message with tool
calls. Never wait for background work with a foreground `sleep` or polling
loop, which holds up completion notices until the foreground command exits.
Your turn does not end until background work ends; you then continue, and your
last message after background work ends is the result.
