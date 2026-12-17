# Pipeline

## Levels

- Low: small, fully specified tasks. e.g. Haiku, GPT Luna
- Medium: default. e.g. Sonnet, GPT Terra
- High: design and review. e.g. Opus, GPT Sol

## Steps

1. Analyze (Medium)
   - Map the request to approved user stories.
   - Stop and ask the owner when no story matches.
2. Design (High)
   - Write the design.
   - A separate High model reviews it adversarially against the user stories and principles.
   - Frontend work includes an interactive mockup. Stop until the owner approves it.
3. Implement (Medium)
   - Split the design into tasks.
   - Low subagents implement and test each task.
4. Review (High)
   - A separate High model reviews the result adversarially against the design, user stories, and principles.
   - Return to Implement when findings exist. After 2 failed rounds, stop and ask the owner.
5. Deliver (Medium)
   - Report the result to the owner.

## Shortcuts

- Changes without behavior change run Implement and Deliver only. e.g. typos,
formatting, renames.
- Bug fixes within an approved user story skip Design.
- All other changes run every step.
