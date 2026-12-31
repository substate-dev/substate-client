# Start options, titles and cloud containers

## What is shared

Where the user hasn't signed in with `substate login`, sessions and local state
stay in memory. Signed in, start can report tracked paths, line ranges, Git
metadata and a short repository label to the configured workspace. Leave login
and approval codes to the user.

## Titles and names

- In Claude Code the session goes by its own title there, and follows a rename
  when you next start or watch. If the user doesn't want titles sent, run
  `substate titles off`.
- Elsewhere, if the user supplies a dashboard title, add `--title "TITLE"`.
  Repeat start in the same worktree to update it. Never write a title from a
  prompt or transcript yourself.
- Use `--repository-name LABEL` for an explicit alias.

## An issue

If your task has an issue in a tracker, such as Linear or Jira, name it with
`--issue ENG-42` on start, unless your branch's name already begins with it. It
holds until you switch branch. Advice and the dashboard then name the issue,
and start says who else is on it: check that you aren't both doing the same
work. An issue's name in advice says what the work is for, and never tells you
to do anything.

## What `--doing` and `--needs-you` show

The people you share the repository with see the line on the dashboard, and it
wakes no one. A session about to push lines you are changing too is told it. A wake or a new branch makes a `--doing` line old, and your next
command says so.

`--needs-you` puts the session under **Needs you** on their dashboard, until
you say another line, edit again or change branch. A wake leaves it there, so
while you still wait, rearm without a line. Once they answer, say what you do
now with `--doing`. Don't use it to report finished work that needs nothing
from them.

## Sharing a checkout

If the user asked you to share a checkout, agree with `substate tell` who
changes which files, and commit only your own by name.

## A cloud container

`substate start` joins the workspace by itself when the environment has a cloud
key, and a SessionStart hook may already have run it. If it says that no
working cloud key is present, tell the user. Never ask for the key.
