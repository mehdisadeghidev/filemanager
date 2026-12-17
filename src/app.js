(() => {
  const ctx = document.getElementById("ctx");
  const wrap = document.querySelector(".wrap");
  const path = wrap.dataset.path;
  const newDlg = document.getElementById("new-folder-dialog");
  const transferDlg = document.getElementById("transfer-dialog");
  const deleteDlg = document.getElementById("delete-dialog");
  const uploadForm = document.getElementById("upload-form");
  const uploadInput = document.getElementById("upload-input");
  const dropzone = document.getElementById("dropzone");
  const topMenu = document.querySelector(".top-menu");
  const newBtn = ctx.querySelector('[data-act="new-folder"]');
  const uploadBtn = ctx.querySelector('[data-act="upload"]');
  const copyBtn = ctx.querySelector('[data-act="copy"]');
  const moveBtn = ctx.querySelector('[data-act="move"]');
  const downloadLink = ctx.querySelector('[data-act="download"]');
  const deleteBtn = ctx.querySelector('[data-act="delete"]');
  const selectionBar = document.getElementById("selection-bar");
  const selectionCount = document.getElementById("selection-count");
  const selected = new Set();
  let row = null;
  let pendingUploadPath = path;

  const itemRows = () => Array.from(document.querySelectorAll("tr.item"));
  const syncSelection = () => {
    itemRows().forEach((r) => r.classList.toggle("selected", selected.has(r.dataset.rel)));
    selectionCount.textContent = `${selected.size} selected`;
    selectionBar.hidden = selected.size === 0;
  };
  const clearSelection = () => { selected.clear(); syncSelection(); };
  const targetsFor = (r) => {
    if (!r) return [];
    if (selected.has(r.dataset.rel)) return itemRows().filter((x) => selected.has(x.dataset.rel));
    return [r];
  };
  const pathsOf = (targets) => targets.map((t) => t.dataset.rel);
  const labelOf = (targets) => targets.length === 1 ? targets[0].dataset.name : `${targets.length} items`;
  const folderSearch = document.getElementById("folder-search");
  const pickerCurrent = document.getElementById("picker-current");
  const pickerUp = document.getElementById("picker-up");
  const pickerHome = document.getElementById("picker-home");
  const pickerList = document.getElementById("picker-list");
  const pickerEmpty = document.getElementById("picker-empty");
  const pickerNewBtn = document.getElementById("picker-new-btn");
  const pickerNew = document.getElementById("picker-new");
  const pickerNewName = document.getElementById("picker-new-name");
  const pickerNewCreate = document.getElementById("picker-new-create");
  const pickerNewCancel = document.getElementById("picker-new-cancel");
  const pickerError = document.getElementById("picker-error");
  let browsePath = path;
  let pickerSeq = 0;
  let pickerAbort = null;

  const setBrowsePath = (next) => {
    browsePath = next;
    transferDlg.querySelector('[name="dst_dir"]').value = browsePath;
    pickerCurrent.textContent = browsePath ? `/${browsePath}` : "Home";
    pickerUp.hidden = !browsePath;
    pickerHome.hidden = !browsePath;
  };
  const renderFolders = (entries, searching) => {
    pickerList.textContent = "";
    pickerEmpty.hidden = entries.length > 0;
    pickerEmpty.textContent = searching ? "No matching folders" : "No folders here";
    for (const entry of entries) {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = searching ? entry.rel : entry.name;
      button.dataset.folder = entry.rel;
      pickerList.append(button);
    }
  };
  const loadFolders = async (query) => {
    const seq = ++pickerSeq;
    if (pickerAbort) pickerAbort.abort();
    const controller = new AbortController();
    pickerAbort = controller;
    const endpoint = new URL("/folders", location.origin);
    if (query && query.trim()) endpoint.searchParams.set("q", query.trim());
    else endpoint.searchParams.set("path", browsePath);
    try {
      const response = await fetch(endpoint, { signal: controller.signal });
      if (!response.ok) throw new Error("request failed");
      const data = await response.json();
      if (seq !== pickerSeq) return;
      renderFolders(data.entries, !!(query && query.trim()));
    } catch (error) {
      if (seq === pickerSeq && error.name !== "AbortError") {
        pickerList.textContent = "";
        pickerEmpty.hidden = false;
        pickerEmpty.textContent = "Could not load folders";
      }
    }
  };
  const enterFolder = (rel) => {
    folderSearch.value = "";
    setBrowsePath(rel);
    loadFolders("");
  };
  const hideNewFolder = () => {
    pickerNew.hidden = true;
    pickerNewName.value = "";
    pickerError.hidden = true;
  };
  const createPickerFolder = async () => {
    const name = pickerNewName.value.trim();
    if (!name) {
      pickerError.textContent = "enter a folder name";
      pickerError.hidden = false;
      pickerNewName.focus();
      return;
    }
    pickerError.hidden = true;
    try {
      const response = await fetch("/folders", {
        method: "POST",
        headers: { "Content-Type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({ path: browsePath, name }),
      });
      if (!response.ok) throw new Error("request failed");
      const data = await response.json();
      if (!data.ok) {
        pickerError.textContent = data.message;
        pickerError.hidden = false;
        return;
      }
      hideNewFolder();
      folderSearch.value = "";
      setBrowsePath(data.rel);
      loadFolders("");
    } catch (error) {
      pickerError.textContent = "could not create folder";
      pickerError.hidden = false;
    }
  };
  const openFolderPicker = () => {
    folderSearch.value = "";
    setBrowsePath(path);
    pickerList.textContent = "";
    pickerEmpty.hidden = true;
    hideNewFolder();
    loadFolders("");
  };
  pickerNewBtn.addEventListener("click", () => {
    pickerError.hidden = true;
    pickerNew.hidden = false;
    pickerNewName.value = "";
    pickerNewName.focus();
  });
  pickerNewCancel.addEventListener("click", hideNewFolder);
  pickerNewCreate.addEventListener("click", createPickerFolder);
  pickerNewName.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      createPickerFolder();
    } else if (e.key === "Escape") {
      e.preventDefault();
      hideNewFolder();
    }
  });
  pickerNewName.addEventListener("input", () => { pickerError.hidden = true; });
  pickerUp.addEventListener("click", () => {
    enterFolder(browsePath.split("/").slice(0, -1).join("/"));
  });
  pickerHome.addEventListener("click", () => enterFolder(""));
  pickerList.addEventListener("click", (e) => {
    const btn = e.target.closest("[data-folder]");
    if (!btn) return;
    enterFolder(btn.dataset.folder);
  });
  folderSearch.addEventListener("input", () => loadFolders(folderSearch.value));

  const openTransfer = (act, targets) => {
    if (!targets.length) return;
    const form = transferDlg.querySelector("form");
    form.querySelector('[name="op"]').value = act;
    form.querySelector('[name="src_paths"]').value = JSON.stringify(pathsOf(targets));
    const label = act === "copy" ? "Copy" : "Move";
    transferDlg.querySelector("h3").textContent = label;
    transferDlg.querySelector(".item-name").textContent = labelOf(targets);
    transferDlg.querySelector('button[type="submit"]').textContent = `${label} here`;
    openFolderPicker();
    transferDlg.showModal();
  };
  const openDelete = (targets) => {
    if (!targets.length) return;
    const form = deleteDlg.querySelector("form");
    form.querySelector('[name="paths"]').value = JSON.stringify(pathsOf(targets));
    deleteDlg.querySelector(".item-name").textContent = labelOf(targets);
    deleteDlg.showModal();
  };

  const hide = () => { ctx.hidden = true; };
  const place = (x, y) => {
    ctx.hidden = false;
    ctx.style.left = "0px";
    ctx.style.top = "0px";
    const r = ctx.getBoundingClientRect();
    ctx.style.left = Math.max(6, Math.min(x, innerWidth - r.width - 8)) + "px";
    ctx.style.top = Math.max(6, Math.min(y, innerHeight - r.height - 8)) + "px";
  };

  const targetPath = () => (row && row.dataset.dir === "true" ? row.dataset.rel : path);

  const startUpload = (destPath) => {
    pendingUploadPath = destPath;
    uploadInput.value = "";
    uploadInput.click();
  };

  uploadInput.addEventListener("change", () => {
    if (!uploadInput.files.length) return;
    uploadForm.querySelector('[name="path"]').value = pendingUploadPath;
    uploadForm.submit();
  });

  const openNewFolder = (destPath) => {
    const name = newDlg.querySelector('[name="name"]');
    name.value = "";
    newDlg.querySelector('[name="path"]').value = destPath;
    newDlg.showModal();
    name.focus();
  };

  const searchInput = document.querySelector('form.search input[name="q"]');
  const tbody = document.querySelector("tbody");
  const listUrl = (rel) => rel ? `/?${new URLSearchParams({ path: rel })}` : "/";
  const downloadUrl = (rel) => `/download?${new URLSearchParams({ path: rel })}`;
  const renderResults = (data) => {
    tbody.textContent = "";
    if (!data.entries.length) {
      const tr = document.createElement("tr");
      const td = document.createElement("td");
      td.colSpan = 3;
      td.className = "empty";
      td.textContent = searchInput.value.trim() ? "No matches" : "This folder is empty";
      tr.append(td);
      tbody.append(tr);
    } else {
      for (const entry of data.entries) {
        const tr = document.createElement("tr");
        tr.className = "item";
        tr.dataset.rel = entry.rel;
        tr.dataset.name = entry.name;
        tr.dataset.dir = entry.is_dir ? "true" : "false";
        tr.dataset.download = entry.is_dir ? "" : downloadUrl(entry.rel);
        const nameTd = document.createElement("td");
        const link = document.createElement("a");
        link.href = entry.is_dir ? listUrl(entry.rel) : downloadUrl(entry.rel);
        const label = searchInput.value.trim() ? entry.rel : entry.name;
        link.textContent = label + (entry.is_dir ? "/" : "");
        nameTd.append(link);
        const sizeTd = document.createElement("td");
        sizeTd.className = "size";
        sizeTd.textContent = entry.size;
        const ageTd = document.createElement("td");
        ageTd.className = "age hide-sm";
        ageTd.textContent = entry.age;
        tr.append(nameTd, sizeTd, ageTd);
        tbody.append(tr);
      }
    }
    selected.clear();
    row = null;
    syncSelection();
    hide();
  };
  let searchSeq = 0;
  let searchAbort = null;
  const liveSearch = async () => {
    const q = searchInput.value;
    const seq = ++searchSeq;
    const pageUrl = new URL(location.href);
    if (path) pageUrl.searchParams.set("path", path);
    else pageUrl.searchParams.delete("path");
    if (q.trim()) pageUrl.searchParams.set("q", q);
    else pageUrl.searchParams.delete("q");
    history.replaceState(null, "", pageUrl);
    if (searchAbort) searchAbort.abort();
    const controller = new AbortController();
    searchAbort = controller;
    const endpoint = new URL("/search", location.origin);
    if (path) endpoint.searchParams.set("path", path);
    endpoint.searchParams.set("q", q);
    try {
      const response = await fetch(endpoint, { signal: controller.signal });
      if (!response.ok) return;
      const data = await response.json();
      if (seq !== searchSeq) return;
      renderResults(data);
    } catch (error) {
      if (error.name !== "AbortError") console.error(error);
    }
  };
  searchInput.addEventListener("input", liveSearch);
  document.querySelector("form.search").addEventListener("submit", (event) => {
    event.preventDefault();
    liveSearch();
  });

  document.addEventListener("contextmenu", (e) => {
    if (e.target.closest("input, select, textarea, dialog")) return;
    e.preventDefault();
    row = e.target.closest("tr.item");
    if (!row || !selected.has(row.dataset.rel)) {
      selected.clear();
      syncSelection();
    }
    const targets = targetsFor(row);
    const single = targets.length === 1 ? targets[0] : null;
    const isDir = !!single && single.dataset.dir === "true";
    const folderTarget = !row || isDir;
    uploadBtn.hidden = !folderTarget;
    newBtn.hidden = !folderTarget;
    copyBtn.hidden = targets.length === 0;
    moveBtn.hidden = targets.length === 0;
    downloadLink.hidden = !single || isDir;
    deleteBtn.hidden = targets.length === 0;
    place(e.clientX, e.clientY);
  });
  document.addEventListener("click", (e) => {
    const tr = e.target.closest("tr.item");
    if (tr && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      const rel = tr.dataset.rel;
      if (selected.has(rel)) selected.delete(rel);
      else selected.add(rel);
      syncSelection();
      hide();
      return;
    }
    if (!ctx.contains(e.target)) hide();
    if (topMenu.open && !topMenu.contains(e.target)) topMenu.open = false;
    if (selected.size && !e.target.closest(".selection-bar, .ctx, dialog, .top-menu")) clearSelection();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      hide();
      topMenu.open = false;
      if (selected.size) clearSelection();
    }
  });
  window.addEventListener("resize", hide);

  ctx.addEventListener("click", (e) => {
    const btn = e.target.closest("[data-act]");
    if (!btn) return;
    e.preventDefault();
    hide();
    const act = btn.dataset.act;
    if (act === "upload") {
      startUpload(targetPath());
    } else if (act === "new-folder") {
      openNewFolder(targetPath());
    } else if (act === "copy" || act === "move") {
      openTransfer(act, targetsFor(row));
    } else if (act === "download" && row) {
      window.location.href = row.dataset.download;
    } else if (act === "delete") {
      openDelete(targetsFor(row));
    }
  });

  selectionBar.addEventListener("click", (e) => {
    const btn = e.target.closest("[data-bulk]");
    if (!btn) return;
    const act = btn.dataset.bulk;
    if (act === "clear") { clearSelection(); return; }
    const targets = itemRows().filter((r) => selected.has(r.dataset.rel));
    if (act === "copy" || act === "move") openTransfer(act, targets);
    else if (act === "delete") openDelete(targets);
  });

  topMenu.querySelectorAll("[data-top]").forEach((btn) => {
    btn.addEventListener("click", () => {
      topMenu.open = false;
      const act = btn.dataset.top;
      if (act === "upload") startUpload(path);
      else if (act === "new-folder") openNewFolder(path);
    });
  });

  document.querySelectorAll("[data-close]").forEach((btn) => {
    btn.addEventListener("click", () => btn.closest("dialog").close());
  });

  document.querySelectorAll(".toast").forEach((toast) => {
    const dismiss = () => {
      toast.classList.add("hide");
      setTimeout(() => toast.remove(), 220);
    };
    toast.addEventListener("click", dismiss);
    setTimeout(dismiss, 4000);
  });

  const hasFiles = (e) => e.dataTransfer && Array.from(e.dataTransfer.types).includes("Files");
  let dragDepth = 0;
  window.addEventListener("dragenter", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dragDepth++;
    dropzone.hidden = false;
  });
  window.addEventListener("dragover", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
  });
  window.addEventListener("dragleave", () => {
    if (dragDepth === 0) return;
    dragDepth--;
    if (dragDepth === 0) dropzone.hidden = true;
  });
  window.addEventListener("drop", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dragDepth = 0;
    dropzone.hidden = true;
    const files = e.dataTransfer.files;
    if (!files || !files.length) return;
    uploadForm.querySelector('[name="path"]').value = path;
    uploadInput.files = files;
    uploadForm.submit();
  });
})();
