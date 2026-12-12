// Fill only empty fields (#1002): a plan that writes a field only where the
// file has no value in it.
//
// FROM NAME, FROM TEXT, GENERATOR and the online import produce a value for
// every field they know. With this switch on, a field change whose file
// already holds a value is dropped, so a good value is kept. A field change
// carries the file's value as `old`, so the plan itself says which fields are
// empty. A file left with nothing to write drops out of the plan, unless it
// still renames, gains a cover or changes a tag block.
//
// Applied to the finished plan, after the chain: what the preview shows is
// what is written.
//
// No imports, so the unit tests load it as it is.

// The plan with only the changes to empty fields, and a note that says how
// many fields with a value were left as they are. `kept` is that number.
function keepEmptyFields(plan) {
  if (!plan) return { plan, kept: 0 };
  let kept = 0;
  const changes = [];
  for (const change of plan.changes || []) {
    const tagChanges = (change.tag_changes || []).filter((fieldChange) => {
      const empty = String(fieldChange.old ?? "").trim() === "";
      if (!empty) kept += 1;
      return empty;
    });
    const other =
      !!change.rename_to || !!change.cover_change || (change.block_changes || []).length > 0;
    if (tagChanges.length > 0 || other) changes.push({ ...change, tag_changes: tagChanges });
  }
  if (kept === 0) return { plan, kept };
  const notes = [...(plan.notes || []), { code: "plan.filledKept", args: {}, count: kept }];
  return { plan: { ...plan, changes, notes }, kept };
}

// The panel's switch, as it was left (#1002): each panel keeps its own, since
// filling the gaps from a file name and replacing from a release are
// different habits.
function bindFillEmptySwitch(input, storageKey) {
  if (!input) return;
  try {
    input.checked = localStorage.getItem(storageKey) === "1";
  } catch (e) {
    /* unavailable: the switch starts off */
  }
  input.addEventListener("change", () => {
    try {
      localStorage.setItem(storageKey, input.checked ? "1" : "0");
    } catch (e) {
      /* unavailable: the choice lasts for this window only */
    }
  });
}

// The plan as the switch leaves it: filtered when it is on, as it is when off.
function fillEmptyPlan(on, plan) {
  return on ? keepEmptyFields(plan) : { plan, kept: 0 };
}

export { keepEmptyFields, bindFillEmptySwitch, fillEmptyPlan };
