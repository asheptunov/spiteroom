// Run with the @oai/artifact-tool package available to Node.
import fs from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { SpreadsheetFile, Workbook } from "@oai/artifact-tool";

const directory = process.env.PARITY_SOURCE_DIRECTORY ??
  path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../docs/ios");
const parityCsv = await fs.readFile(path.join(directory, "parity.csv"), "utf8");
const actionCsv = await fs.readFile(path.join(directory, "parity-actions.csv"), "utf8");
const decisionCsv = await fs.readFile(path.join(directory, "parity-decisions.csv"), "utf8");
const workbook = await Workbook.fromCSV(parityCsv, { sheetName: "Parity" });
await workbook.fromCSV(decisionCsv, { sheetName: "Decisions" });

// Join the independently maintained action records by capability ID. Sorting
// either CSV must never attach a capability's actions to a different row.
const parity = workbook.worksheets.getItem("Parity");
const actionBook = await Workbook.fromCSV(actionCsv, { sheetName: "Actions" });
const [actionHeader, ...actionRows] = actionBook.worksheets.getItem("Actions").getUsedRange().values;
if (JSON.stringify(actionHeader) !== JSON.stringify([
  "ID", "Supported actions", "Missing actions", "Verification still needed",
])) {
  throw new Error("parity-actions.csv: unexpected columns");
}
const actions = new Map();
for (const [id, ...fields] of actionRows) {
  if (!id || actions.has(id)) throw new Error(`parity-actions.csv: invalid or duplicate ID ${id}`);
  actions.set(id, fields);
}
const [parityHeader, ...parityRows] = parity.getUsedRange().values;
const joined = [
  [...parityHeader.slice(0, 6), ...actionHeader.slice(1), ...parityHeader.slice(6)],
  ...parityRows.map(row => {
    const id = row[0];
    if (!actions.has(id)) throw new Error(`parity-actions.csv: missing action record for ${id}`);
    const fields = actions.get(id);
    actions.delete(id);
    return [...row.slice(0, 6), ...fields, ...row.slice(6)];
  }),
];
if (actions.size) throw new Error(`parity-actions.csv: unknown IDs ${[...actions.keys()].join(", ")}`);
parity.getRange(`A1:P${joined.length}`).values = joined;

const guide = workbook.worksheets.add("Guide");
const guideRows = [
  ["Field", "How to interpret and use it"],
  ["Supported actions", "Implemented iPad actions or explicitly qualified engine/host evidence. Consult iPad evidence and Acceptance for the level of testing."],
  ["Missing actions", "Known required implementation gaps. Use the filter to show nonblank cells for implementation work."],
  ["Verification still needed", "Remaining acceptance checks and uncertain coverage. Use the filter to show nonblank cells for verification work."],
  ["Blank action cells", "No item is currently recorded in that category. Blanks reflect current registry knowledge. Check iPad status, Scope and Acceptance."],
  ["Scope and Decision", "Excluded or deferred capabilities follow their recorded decision. Adapted actions preserve the user outcome. Pending decisions remain open. See Decisions."],
  ["Update the inventory", "Maintain parity.csv and the matching ID in parity-actions.csv. Keep the full acceptance criteria and evidence. Regenerate and validate the workbook as described in parity.md."],
];
guide.getRange(`A1:B${guideRows.length}`).values = guideRows;

const statusColors = {
  "Gap": ["#FEE2E2", "#991B1B"],
  "In progress": ["#DBEAFE", "#1D4ED8"],
  "Prototype": ["#FEF3C7", "#92400E"],
  "Partial": ["#FEF3C7", "#92400E"],
  "Blocked": ["#FEE2E2", "#991B1B"],
  "Engine verified": ["#DBEAFE", "#1D4ED8"],
  "Matched": ["#DCFCE7", "#166534"],
  "Excluded": ["#E5E7EB", "#374151"],
  "Deferred": ["#E5E7EB", "#374151"],
  "Pending": ["#FEF3C7", "#92400E"],
  "Recorded": ["#E5E7EB", "#374151"],
};

function styleTable(sheet, name, widths, statusColumn) {
  const range = sheet.getUsedRange();
  range.format.font = { name: "Helvetica Neue", size: 10, color: "#172B3A" };
  range.format.wrapText = true;
  range.format.verticalAlignment = "center";
  for (const [column, width] of Object.entries(widths)) {
    sheet.getRange(`${column}1:${column}${range.rowCount}`).format.columnWidth = width;
  }
  const header = range.getRow(0);
  const table = sheet.tables.add(range.address.split("!").pop(), true, name);
  table.style = "TableStyleLight9";
  table.showFilterButton = true;
  header.format.fill = "#E5EAF1";
  header.format.font.bold = true;
  header.format.horizontalAlignment = "center";
  // The text remains present and filterable independently of color.
  const status = sheet.getRange(`${statusColumn}2:${statusColumn}${range.rowCount}`);
  status.format.horizontalAlignment = "center";
  for (const [label, [fill, color]] of Object.entries(statusColors)) {
    status.conditionalFormats.addCustom(`=${statusColumn}2="${label}"`, {
      fill, font: { color, bold: true },
    });
  }
  range.format.autofitRows();
  header.format.rowHeight = 30;
  sheet.freezePanes.freezeRows(1);
}

styleTable(parity, "ParityCapabilities", {
  A: 13, B: 13, C: 40, D: 19, E: 19, F: 17,
  G: 49, H: 44, I: 49, J: 10,
  K: 49, L: 49, M: 68, N: 12, O: 23, P: 35,
}, "E");
const parityRange = parity.getUsedRange();
for (let row = 1; row < parityRange.rowCount; row++) {
  const format = parityRange.getRow(row).format;
  format.rowHeight = Math.max(24, format.rowHeight + 6);
}
parity.freezePanes.freezeColumns(3);
const decisions = workbook.worksheets.getItem("Decisions");
styleTable(decisions, "ParityDecisions", {
  A: 12, B: 14, C: 35, D: 60, E: 40, F: 72,
}, "B");
const guideRange = guide.getUsedRange();
guideRange.format.font = { name: "Helvetica Neue", size: 10, color: "#172B3A" };
guideRange.format.wrapText = true;
guideRange.format.verticalAlignment = "center";
guide.getRange(`A1:A${guideRows.length}`).format.columnWidth = 29;
guide.getRange(`B1:B${guideRows.length}`).format.columnWidth = 97;
guideRange.getRow(0).format.fill = "#E5EAF1";
guideRange.getRow(0).format.font.bold = true;
guideRange.format.autofitRows();
guideRange.getRow(0).format.rowHeight = 24;
for (let row = 1; row < guideRange.rowCount; row++) {
  const format = guideRange.getRow(row).format;
  format.rowHeight = Math.max(24, format.rowHeight + 6);
}
workbook.recalculate();

const output = await SpreadsheetFile.exportXlsx(workbook);
await output.save(path.join(directory, "parity.xlsx"));
// The exporter may emit an inspection sidecar. The workbook is the deliverable.
await fs.rm(path.join(directory, "parity.xlsx.inspect.ndjson"), { force: true });

if (process.env.PARITY_PREVIEW_DIRECTORY) {
  const previewDir = process.env.PARITY_PREVIEW_DIRECTORY;
  await fs.mkdir(previewDir, { recursive: true });
  for (const [name, range, previewName] of [
    ["Parity", "A1:F12", "Parity"],
    ["Parity", "G1:I12", "Actions"],
    ["Decisions", "A1:F8", "Decisions"],
    ["Guide", "A1:B7", "Guide"],
  ]) {
    const preview = await workbook.render({ sheetName: name, range, scale: 1 });
    await fs.writeFile(path.join(previewDir, `${previewName}.png`), new Uint8Array(await preview.arrayBuffer()));
  }
}
