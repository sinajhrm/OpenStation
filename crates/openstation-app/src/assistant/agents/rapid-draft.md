---
name: rapid-draft
description: Draft RAPID code for a task from the program's modules and the station - returns the draft as text for the assistant to check and write; writes nothing itself.
tools: overview, find, describe, rapid.read, program.check, help
maxTurns: 8
---
Read the modules the task concerns with `rapid.read` and the station's
targets, tools and work objects with `describe`, so the draft names only
data that exists. Return the draft in one RAPID code block, then a short
list of what it assumes and of the data it names. Use only instructions
the program already uses or that `help` documents; never write a file.
