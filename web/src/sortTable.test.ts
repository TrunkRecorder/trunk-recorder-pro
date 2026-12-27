// Sorting a table by its headings (sortTable.tsx). `npm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { inOrderOf, sortClicked, sortRows, type SortColumns } from "./sortTable.tsx";

interface Row {
  id: number;
  says: string | null;
  n: number;
}
const columns: SortColumns<Row, "id" | "says" | "n"> = { id: { by: (r) => r.id }, says: { by: (r) => r.says }, n: { by: (r) => r.n, first: "down" } };
const rows: Row[] = [{ id: 1, says: "RAN 10", n: 5 }, { id: 2, says: "", n: 12 }, { id: 3, says: "RAN 9", n: 5 }, { id: 4, says: null, n: 0 }, { id: 5, says: "ran 9", n: 100 }];
const ids = (column: "id" | "says" | "n", way: "up" | "down") => sortRows(rows, columns, { column, way }).map((r) => r.id);

test("numbers and words sort by value, and what says nothing is last either way", () => {
  assert.deepEqual(ids("n", "up"), [4, 1, 3, 2, 5]);
  assert.deepEqual(ids("says", "up"), [3, 5, 1, 2, 4]);
  assert.deepEqual(ids("says", "down"), [1, 3, 5, 2, 4]);
});

test("rows a column can't tell apart stay as they came, either way", () => {
  assert.deepEqual(ids("n", "down"), [5, 2, 1, 3, 4]);
  assert.deepEqual(rows.map((r) => r.id), [1, 2, 3, 4, 5], "the list itself isn't sorted");
});

test("a click sorts by a column, its own way round first; another turns it round", () => {
  const byN = sortClicked({ column: "id", way: "up" }, "n", columns);
  assert.deepEqual(byN, { column: "n", way: "down" });
  assert.deepEqual(sortClicked(byN, "n", columns), { column: "n", way: "up" });
  assert.deepEqual(sortClicked(byN, "says", columns), { column: "says", way: "up" });
});

test("rows held keep their places: one gone closes up, a new one goes last", () => {
  const now = [{ id: 9 }, { id: 3 }, { id: 1 }];
  assert.deepEqual(inOrderOf(now, [1, 2, 3], (r) => r.id).map((r) => r.id), [1, 3, 9]);
});
