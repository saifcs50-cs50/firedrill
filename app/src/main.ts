import { api, type SelftestOutcome } from "./ipc";

/** Look up a required element, failing loudly rather than silently doing nothing. */
function element<T extends HTMLElement>(id: string): T {
  const found = document.getElementById(id);
  if (!found) throw new Error(`missing element #${id}`);
  return found as T;
}

function text(value: string): Text {
  return document.createTextNode(value);
}

async function loadEnvironment(): Promise<void> {
  const detail = element("guarantee-detail");
  const engineLine = element("engine-line");
  try {
    const status = await api.status();
    detail.textContent =
      `${status.support_dir}  ·  schema v${status.schema_version}`;
    engineLine.textContent = `${status.engine} · ${status.platform}/${status.arch}`;
  } catch (error) {
    detail.textContent = `Environment unavailable: ${String(error)}`;
    detail.classList.add("error");
  }
}

async function loadSandbox(): Promise<void> {
  const facts = element("sandbox-facts");
  try {
    const state = await api.sandboxState();
    // Clear after the await, so overlapping reloads cannot stack rows or notes.
    facts.replaceChildren();
    facts.parentElement?.querySelector(".note")?.remove();
    const rows: [string, string][] = [
      ["Path", state.path],
      ["In use", state.in_use_human],
      ["Cap", state.cap_human],
      ["Volume free", state.free_human],
      ["Floor", state.floor_human],
      ["Drill allowance", state.allowance_human],
    ];
    for (const [label, value] of rows) {
      const dt = document.createElement("dt");
      dt.append(text(label));
      const dd = document.createElement("dd");
      dd.append(text(value));
      facts.append(dt, dd);
    }
    if (state.allowance_bytes === 0) {
      const note = document.createElement("p");
      note.className = "note";
      note.append(
        text("Drills will abort until space is freed or the floor is lowered."),
      );
      facts.after(note);
    }
  } catch (error) {
    facts.replaceChildren();
    const dd = document.createElement("dd");
    dd.className = "error";
    dd.append(text(String(error)));
    facts.append(dd);
  }
}

async function loadTools(): Promise<void> {
  const list = element("tools");
  list.replaceChildren();
  try {
    for (const tool of await api.tools()) {
      const item = document.createElement("li");

      const dot = document.createElement("span");
      dot.className = `dot ${tool.available ? "on" : "off"}`;
      item.append(dot);

      const body = document.createElement("div");
      body.append(text(tool.summary));
      if (!tool.available) {
        const hint = document.createElement("code");
        hint.append(text(tool.install_hint));
        body.append(hint);
      } else if (tool.needs_elevation) {
        const hint = document.createElement("code");
        hint.append(
          text("usually needs root to read a device — FireDrill will not escalate"),
        );
        body.append(hint);
      }
      item.append(body);
      list.append(item);
    }
  } catch (error) {
    const item = document.createElement("li");
    item.className = "error";
    item.append(text(String(error)));
    list.append(item);
  }
}

function metric(value: string, label: string): HTMLElement {
  const box = document.createElement("div");
  box.className = "metric";
  const strong = document.createElement("b");
  strong.append(text(value));
  const span = document.createElement("span");
  span.append(text(label));
  box.append(strong, span);
  return box;
}

function partialReason(outcome: SelftestOutcome): string {
  const { denied, other } = outcome.skipped;
  const reasons = [
    `This proof covers ${outcome.files_verified} files, not the whole folder.`,
  ];
  if (denied + other > 0) reasons.push(`${denied + other} could not be read.`);
  if (denied > 0) {
    reasons.push("macOS denied access: grant Full Disk Access in System Settings.");
  }
  if (outcome.files_too_large > 0) {
    reasons.push(`${outcome.files_too_large} were over the size limit.`);
  }
  if (outcome.file_limit_reached) {
    reasons.push("The file limit was reached, so the rest were not checked.");
  }
  return reasons.join(" ");
}

function renderOutcome(outcome: SelftestOutcome): void {
  const panel = element("selftest-result");
  panel.replaceChildren();
  panel.hidden = false;

  const verdict = document.createElement("p");
  verdict.className = "verdict";
  if (!outcome.source_unchanged) {
    verdict.classList.add("bad");
    verdict.append(
      text(`✗ ${outcome.differences.length} entries changed in the source`),
    );
  } else if (outcome.files_mismatched > 0) {
    verdict.classList.add("bad");
    verdict.append(
      text(`✗ ${outcome.files_mismatched} files did not survive a restore intact`),
    );
  } else if (outcome.restores_failed > 0) {
    verdict.classList.add("bad");
    verdict.append(text(`✗ ${outcome.restores_failed} files could not be restored`));
  } else if (outcome.files_verified === 0) {
    verdict.classList.add("partial");
    verdict.append(text("Nothing was verified"));
  } else {
    verdict.classList.add(outcome.partial ? "partial" : "ok");
    verdict.append(text(`✓ ${outcome.files_verified} files verified, unchanged`));
  }

  if (outcome.source_unchanged) {
    const detail = document.createElement("small");
    detail.append(text("source unchanged: size, mtime, inode, mode and SHA-256"));
    verdict.append(detail);
  }
  panel.append(verdict);

  const metrics = document.createElement("div");
  metrics.className = "metrics";
  metrics.append(
    metric(String(outcome.files_restored), "restored"),
    metric(String(outcome.files_verified), "hash verified"),
    metric(outcome.bytes_moved_human, "moved"),
    metric(outcome.throughput_human, "throughput"),
    metric(`${(outcome.duration_ms / 1000).toFixed(1)}s`, "elapsed"),
  );
  panel.append(metrics);

  if (outcome.differences.length > 0) {
    const list = document.createElement("ul");
    list.className = "diffs";
    for (const difference of outcome.differences.slice(0, 20)) {
      const item = document.createElement("li");
      item.append(text(difference));
      list.append(item);
    }
    panel.append(list);
  }

  // A partial proof must announce that it is partial, and say why.
  if (outcome.partial) {
    const note = document.createElement("p");
    note.className = "note";
    note.append(text(partialReason(outcome)));
    panel.append(note);
  }

  if (outcome.stopped_early) {
    const note = document.createElement("p");
    note.className = "note";
    note.append(text(`Stopped early: ${outcome.stopped_early}`));
    panel.append(note);
  }

  if (outcome.sandbox_residue > 0) {
    const note = document.createElement("p");
    note.className = "note";
    note.append(text("The sandbox still holds data. Purge it below."));
    panel.append(note);
  }
}

function showError(message: string): void {
  const panel = element("selftest-result");
  panel.replaceChildren();
  panel.hidden = false;
  const paragraph = document.createElement("p");
  paragraph.className = "error";
  paragraph.append(text(message));
  panel.append(paragraph);
}

function wireSelftest(): void {
  const input = element<HTMLInputElement>("selftest-path");
  const run = element<HTMLButtonElement>("selftest-run");
  const cancel = element<HTMLButtonElement>("selftest-cancel");

  const start = async (): Promise<void> => {
    run.disabled = true;
    run.textContent = "Verifying…";
    cancel.hidden = false;
    try {
      renderOutcome(await api.runSelftest(input.value));
    } catch (error) {
      showError(String(error));
    } finally {
      run.disabled = false;
      run.textContent = "Run selftest";
      cancel.hidden = true;
      void loadSandbox();
    }
  };

  run.addEventListener("click", () => void start());
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter") void start();
  });
  cancel.addEventListener("click", () => void api.cancel());
}

function wirePurge(): void {
  const button = element<HTMLButtonElement>("sandbox-purge");
  button.addEventListener("click", () => {
    void (async () => {
      button.disabled = true;
      try {
        const purged = await api.purgeSandbox();
        button.textContent = `Purged ${purged.files_deleted} files (${purged.bytes_freed_human})`;
        await loadSandbox();
      } catch (error) {
        button.textContent = String(error);
      } finally {
        button.disabled = false;
        setTimeout(() => (button.textContent = "Purge now"), 4000);
      }
    })();
  });
}

wireSelftest();
wirePurge();
void loadEnvironment();
void loadSandbox();
void loadTools();
