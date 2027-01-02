// Run with the @oai/artifact-tool package available to Node.
import fs from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { SpreadsheetFile, Workbook } from "@oai/artifact-tool";

const directory = process.env.PARITY_SOURCE_DIRECTORY ??
  path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../docs/ios");
const parityCsv = await fs.readFile(path.join(directory, "parity.csv"), "utf8");
const decisionCsv = await fs.readFile(path.join(directory, "parity-decisions.csv"), "utf8");
const workbook = await Workbook.fromCSV(parityCsv, { sheetName: "Parity" });
await workbook.fromCSV(decisionCsv, { sheetName: "Decisions" });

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
  header.format.rowHeight = 30;
  // The text remains present and filterable independently of color.
  const status = sheet.getRange(`${statusColumn}2:${statusColumn}${range.rowCount}`);
  status.format.horizontalAlignment = "center";
  for (const [label, [fill, color]] of Object.entries(statusColors)) {
    status.conditionalFormats.addCustom(`=${statusColumn}2="${label}"`, {
      fill, font: { color, bold: true },
    });
  }
  range.format.autofitRows();
  sheet.freezePanes.freezeRows(1);
}

const parity = workbook.worksheets.getItem("Parity");
styleTable(parity, "ParityCapabilities", {
  A: 13, B: 13, C: 40, D: 22, E: 19, F: 20, G: 10,
  H: 49, I: 49, J: 68, K: 12, L: 23, M: 35,
}, "E");
parity.freezePanes.freezeColumns(3);
const decisions = workbook.worksheets.getItem("Decisions");
styleTable(decisions, "ParityDecisions", {
  A: 12, B: 14, C: 35, D: 60, E: 40, F: 72,
}, "B");
workbook.recalculate();

const output = await SpreadsheetFile.exportXlsx(workbook);
await output.save(path.join(directory, "parity.xlsx"));
// The exporter may emit an inspection sidecar. The workbook is the deliverable.
await fs.rm(path.join(directory, "parity.xlsx.inspect.ndjson"), { force: true });

if (process.env.PARITY_PREVIEW_DIRECTORY) {
  const previewDir = process.env.PARITY_PREVIEW_DIRECTORY;
  await fs.mkdir(previewDir, { recursive: true });
  for (const [name, range] of [["Parity", "A1:G12"], ["Decisions", "A1:F8"]]) {
    const preview = await workbook.render({ sheetName: name, range, scale: 1 });
    await fs.writeFile(path.join(previewDir, `${name}.png`), new Uint8Array(await preview.arrayBuffer()));
  }
}
