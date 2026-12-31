---
name: fix-wrong-answer
description: How to repair a wrong or missing answer about names, types, impls, methods or calls in ploke. Use when a comparison with rustc, a test or a report shows a wrong link, a wrong type, or something open that rustc knows.
---

# Repair the rule, not the case

The report shows one program. The fault is a rule of ours that differs from rustc's.

1. **Make it small.** Write the shortest program that shows the fault. Let rustc say what is right.
2. **Find the rule in rustc.** Name the file and the function. Read what it does before and after the step you are looking at: twice, half of a rule was taken over and the other half missed.
3. **Say in one sentence what our rule is and what rustc's is.** If that sentence needs the name of a type, a macro or a package from the report, it is not the rule yet.
4. **Look for the other places** that decide the same thing. If there are several, make them one function.
5. **Try to break your repair.** Write a program of another form that the new code would still get wrong: another kind of type, a reference in place of a value, an unknown in the question, a hidden impl. Add it as a test.
6. **Then the numbers.** Compare with rustc on the packages. If known answers get lost, find out why each was known. Do not narrow the rule to get the number back.

Sometimes we have to differ, because ploke has not read everything and rustc has. Then write down what ploke does not know, and stay open exactly there.

If the only repair you find is an exception that rustc does not have, stop and tell whoever gave you the task.

In the commit message: rustc's rule with its file, what ours was, where else you looked.
