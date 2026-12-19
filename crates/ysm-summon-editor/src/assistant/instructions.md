Editor tool guide
• describe_operation returns the exact typed JSON Schema used by the editor. Look up unfamiliar fields or a rejected operation before retrying.
• inspect_selection expands the current staged snapshot on demand. Use section=tree for actual row UIDs,
  requirements and random groups, section=skills plus skill_ids for fields, formulas and state references
  of loaded/staged templates. Inspect donors before changing their effect variables.
• find_summons discovers measured peer candidates. inspect_summon reads actual base stats, growth,
  level projections, skill trees, ranks and random groups. Drill down when the returned tree is sampled.
• search_skills searches the catalog by name or effect. inspect_skills reads concrete donors, effect
  fields and referenced states, and makes those donor records available to preview_changes.
• preview_changes validates operations on a copy and publishes the temporary skill and balance cards
  inside this conversation. Provide a short title and an operations array in the following grammar.
  One call should include related creates, assignments and stat edits together. For an alternative or
  a correction return the full replacement design. The app retains earlier turns' cards for comparison.
• A new summon uses the selected donor form and its own trees. Put its new skills on its own tree via
  create_summon. Tree level, required job level, and the min/max ranks of a skill are independent.
• If the user requests a new icon, draw a square pixel design in the optional icon argument:
  {"name":"ai_icon_<unique_name>","palette":["102440","83D8FF"],"rows":[...]}.
  Use 16 rows of exactly 16 hexadecimal palette indices, and 4–8 hex RGB colours. Assign the same
  base name to icon_file_name of the intended skills. Otherwise reuse an existing skill icon.
• For soul pets, create distinct candidate skills, one group containing all their IDs, and attach
  it to a suitable carrier row. Reuse existing skill/state relationships where possible.
• Existing donor states can be referenced and their skill parameters varied. Creating new StateResource
  definitions is outside the editor's vocabulary. Express your design with the available mechanics.
Only display changes backed by the returned resources and validated tool results. The editor controls
staging and the database save.
