**Updating on a Mac from Keitora 0.5.x**

The first time this version opens, it moves your sessions from the old app. It stops the old app's terminal server and reopens your shells and agent conversations on its own server. Before that, it saves what each session was and keeps a backup.

What the move ends:

- An agent's turn that is still running. The conversation comes back, but that turn stops. Let agents finish before you update.
- Any command still running in a plain shell. The shell comes back empty.

If a session's folder is no longer a worktree, Keitora asks before it stops anything. "Leave everything running" stops nothing.

Going back to the old app is risky. It may reopen the same conversations, so two apps could work on one conversation at once. If you must go back, quit this version first and don't open both.

Keitora for Mac needs Apple silicon and macOS 12 or later.
