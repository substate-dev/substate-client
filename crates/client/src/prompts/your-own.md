Set up a Substate role for me: ongoing work that one listening session takes each time something sets it off.

1. **Interview me** about how it should behave. Ask a question or two at a time, in plain words, with choices and your pick first where you can. Skip what I have said already and what the repository tells you. Find out:
   - What sets it off.
   - What it does then, step by step, and what it leaves alone.
   - What it may do by itself, and when it asks me first.
   - What counts as done, and who hears the result.
2. **Read it back** before you save anything: a short NAME no other role here has, what sets it off, and its prompt in full. The prompt is for a session that hasn’t seen this conversation. It starts with listening for the role, then says all we agreed. Change it until I say yes. If a last change of mine leads you to add anything, read that part back too.
3. **Define it**, with a line on what it is for:

       substate set substate/roles/NAME '{"key":"KEY","is":"VALUE","does":"…"}' --if-version 0

   If nothing sets that key yet, agree with me on what will. If it is the sessions here, offer to add it to this repository’s agent instructions.
4. **Save its prompt**, for whichever session takes the role next:

       substate set prompts/NAME "…" --if-version 0

5. **Follow that prompt** here, and stay on the role.
