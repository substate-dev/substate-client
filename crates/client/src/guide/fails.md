# When a test fails

When a test fails that your change shouldn't affect, ask before you
investigate it: `substate fails TEST --seen`, with the test's
name as the runner prints it. It reports that the test fails for you, and says
who else sees that, whether the default branch has it and who is fixing it.
Don't report a test you are writing or knowingly breaking. To look a test up
that you haven't seen fail, leave out `--seen`: that reports nothing. It needs
the user to be signed in.

The answer gives its reason. Check that the reason holds for your change before
you leave a test alone: others can fail the same test for another cause. When
the failure isn't yours and someone is fixing it, leave it and say so when you
finish. If nobody is, `substate fails TEST --fixing "cause"`
says you are; add `--release` instead if you give it up. `--passed` says it
passes for you now. For a run on a clean copy of the default branch, add
`--at COMMIT` to `--seen`, or to `--passed` if it passed: that settles whose it
is for everyone. `substate fails` lists what fails for others. A
failure leaves that list a day after its last report, unless someone is fixing
it.

Never put output, credentials or personal data in a name or a cause.
