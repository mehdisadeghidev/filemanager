(() => {
  const ctx = document.getElementById("ctx");
  const wrap = document.querySelector(".wrap");
  let path = wrap.dataset.path;
  const newDlg = document.getElementById("new-folder-dialog");
  const renameDlg = document.getElementById("rename-dialog");
  const transferDlg = document.getElementById("transfer-dialog");
  const extractDlg = document.getElementById("extract-dialog");
  const deleteDlg = document.getElementById("delete-dialog");
  const uploadInput = document.getElementById("upload-input");
  const dropzone = document.getElementById("dropzone");
  const toasts = document.getElementById("toasts");
  const topMenu = document.querySelector(".top-menu");
  const newBtn = ctx.querySelector('[data-act="new-folder"]');
  const uploadBtn = ctx.querySelector('[data-act="upload"]');
  const copyBtn = ctx.querySelector('[data-act="copy"]');
  const moveBtn = ctx.querySelector('[data-act="move"]');
  const renameBtn = ctx.querySelector('[data-act="rename"]');
  const downloadLink = ctx.querySelector('[data-act="download"]');
  const extractBtn = ctx.querySelector('[data-act="extract"]');
  const deleteBtn = ctx.querySelector('[data-act="delete"]');
  const compressSub = document.getElementById("compress-sub");
  const compressGroup = document.getElementById("compress-group");
  const barCompress = document.getElementById("bar-compress");
  const barCompressFormats = document.getElementById("bar-compress-formats");
  const selectionBar = document.getElementById("selection-bar");
  const selectionCount = document.getElementById("selection-count");
  const selected = new Set();
  let row = null;
  let pendingUploadPath = path;
  let drag = null;
  let dragItems = null;
  let dragSourceRow = null;
  let dragKeep = null;
  let dropTarget = null;
  let suppressClick = false;

  const dismissToast = (toast) => {
    if (!toast.isConnected) return;
    toast.classList.add("hide");
    setTimeout(() => toast.remove(), 220);
  };
  const showToast = (kind, message) => {
    const toast = document.createElement("div");
    toast.className = `toast ${kind}`;
    toast.setAttribute("role", kind === "err" ? "alert" : "status");
    toast.textContent = message;
    toast.addEventListener("click", () => dismissToast(toast));
    toasts.append(toast);
    setTimeout(() => dismissToast(toast), 4000);
    return toast;
  };

  const itemRows = () => Array.from(document.querySelectorAll("tr.item"));
  const syncSelection = () => {
    itemRows().forEach((r) => r.classList.toggle("selected", selected.has(r.dataset.rel)));
    selectionCount.textContent = `${selected.size} selected`;
    selectionBar.hidden = selected.size === 0;
    if (selected.size === 0) barCompressFormats.hidden = true;
  };
  const clearSelection = () => { selected.clear(); syncSelection(); };
  const targetsFor = (r) => {
    if (!r) return [];
    if (selected.has(r.dataset.rel)) return itemRows().filter((x) => selected.has(x.dataset.rel));
    return [r];
  };
  const pathsOf = (targets) => targets.map((t) => t.dataset.rel);
  const labelOf = (targets) => targets.length === 1 ? targets[0].dataset.name : `${targets.length} items`;
  const parentRel = (rel) => rel.split("/").slice(0, -1).join("/");
  const folderSearch = document.getElementById("folder-search");
  const pickerCurrent = document.getElementById("picker-current");
  const pickerUp = document.getElementById("picker-up");
  const pickerHome = document.getElementById("picker-home");
  const pickerList = document.getElementById("picker-list");
  const pickerEmpty = document.getElementById("picker-empty");
  const pickerNewBtns = document.querySelectorAll(".picker-new-btn");
  const pickerNew = document.getElementById("picker-new");
  const pickerNewName = document.getElementById("picker-new-name");
  const pickerNewCreate = document.getElementById("picker-new-create");
  const pickerNewCancel = document.getElementById("picker-new-cancel");
  const pickerError = document.getElementById("picker-error");
  const picker = document.querySelector(".picker");
  const extractError = document.getElementById("extract-error");
  let activeForm = null;
  let browsePath = path;
  let pickerSeq = 0;
  let pickerAbort = null;
  let pickerTimer = null;

  const setBrowsePath = (next) => {
    browsePath = next;
    if (activeForm) activeForm.querySelector('[name="dst_dir"]').value = browsePath;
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
    if (pickerTimer) {
      clearTimeout(pickerTimer);
      pickerTimer = null;
    }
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
  const openFolderPicker = (form, startPath) => {
    activeForm = form;
    const slot = form.querySelector(".picker-slot");
    if (slot && picker.parentElement !== slot) slot.append(picker);
    folderSearch.value = "";
    setBrowsePath(startPath);
    pickerList.textContent = "";
    pickerEmpty.hidden = true;
    hideNewFolder();
    loadFolders("");
  };
  pickerNewBtns.forEach((btn) => btn.addEventListener("click", () => {
    pickerError.hidden = true;
    pickerNew.hidden = false;
    pickerNewName.value = "";
    pickerNewName.focus();
  }));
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
  const scheduleFolders = () => {
    if (pickerAbort) {
      pickerAbort.abort();
      pickerAbort = null;
    }
    pickerSeq++;
    clearTimeout(pickerTimer);
    pickerTimer = setTimeout(() => {
      pickerTimer = null;
      loadFolders(folderSearch.value);
    }, 250);
  };
  folderSearch.addEventListener("input", scheduleFolders);

  const submitTransfer = (op, srcPaths, dstDir) => {
    const form = document.createElement("form");
    form.method = "post";
    form.action = "/transfer";
    form.hidden = true;
    for (const [name, value] of Object.entries({ op, src_paths: srcPaths, dst_dir: dstDir })) {
      const input = document.createElement("input");
      input.type = "hidden";
      input.name = name;
      input.value = value;
      form.append(input);
    }
    document.body.append(form);
    form.submit();
  };
  const openTransfer = (act, targets) => {
    if (!targets.length) return;
    const form = transferDlg.querySelector("form");
    form.querySelector('[name="op"]').value = act;
    form.querySelector('[name="src_paths"]').value = JSON.stringify(pathsOf(targets));
    const label = act === "copy" ? "Copy" : "Move";
    transferDlg.querySelector("h3").textContent = label;
    transferDlg.querySelector(".item-name").textContent = labelOf(targets);
    transferDlg.querySelector('button[type="submit"]').textContent = `${label} here`;
    openFolderPicker(form, path);
    transferDlg.showModal();
  };
  const compress = async (format, targets, dstDir) => {
    if (!targets.length) return;
    compressSub.hidden = true;
    barCompressFormats.hidden = true;
    hide();
    const count = targets.length;
    const label = count === 1 ? targets[0].dataset.name : `${count} items`;
    const toast = showToast("", `Compressing ${label}…`);
    try {
      const response = await fetch("/compress", {
        method: "POST",
        headers: { "Content-Type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({
          paths: JSON.stringify(pathsOf(targets)),
          format,
          dst_dir: dstDir || "",
        }),
      });
      if (!response.ok) throw new Error("request failed");
      const data = await response.json();
      if (data.ok) {
        location.href = data.redirect || "/";
        return;
      }
      toast.remove();
      showToast("err", data.message || "Compression failed");
    } catch {
      toast.remove();
      showToast("err", "Compression failed");
    }
  };
  const openExtract = (archiveRow) => {
    const form = extractDlg.querySelector("form");
    form.querySelector('[name="path"]').value = archiveRow.dataset.rel;
    form.querySelector('[name="password"]').value = "";
    extractDlg.querySelector(".item-name").textContent = archiveRow.dataset.name;
    extractError.hidden = true;
    extractError.textContent = "";
    const submit = form.querySelector('button[type="submit"]');
    submit.disabled = false;
    submit.textContent = "Extract here";
    openFolderPicker(form, path);
    extractDlg.showModal();
  };
  extractDlg.querySelector("form").addEventListener("submit", async (event) => {
    event.preventDefault();
    const form = event.currentTarget;
    const submit = form.querySelector('button[type="submit"]');
    if (submit.disabled) return;
    extractError.hidden = true;
    const body = new URLSearchParams({
      path: form.querySelector('[name="path"]').value,
      dst_dir: form.querySelector('[name="dst_dir"]').value,
    });
    const password = form.querySelector('[name="password"]').value;
    if (password) body.set("password", password);
    submit.disabled = true;
    submit.textContent = "Extracting…";
    try {
      const response = await fetch("/extract", {
        method: "POST",
        headers: { "Content-Type": "application/x-www-form-urlencoded" },
        body,
      });
      if (!response.ok) throw new Error("request failed");
      const data = await response.json();
      if (data.ok) {
        location.href = data.redirect || "/";
        return;
      }
      extractError.textContent = data.message || "Extraction failed";
      extractError.hidden = false;
      if (data.needs_password) {
        const input = form.querySelector('[name="password"]');
        input.focus();
        input.select();
      }
    } catch {
      extractError.textContent = "Extraction failed";
      extractError.hidden = false;
    }
    submit.disabled = false;
    submit.textContent = "Extract here";
  });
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

  const formatBytes = (bytes) => {
    const units = ["B", "KB", "MB", "GB", "TB"];
    let value = bytes;
    let unit = 0;
    while (value >= 1024 && unit < units.length - 1) {
      value /= 1024;
      unit++;
    }
    return unit === 0 ? `${bytes} B` : `${value.toFixed(1)} ${units[unit]}`;
  };

  const uploadToast = (title, { onPause, onCancel }) => {
    const toast = document.createElement("div");
    toast.className = "toast progress";
    toast.setAttribute("role", "status");
    const row = document.createElement("div");
    row.className = "toast-row";
    const titleEl = document.createElement("span");
    titleEl.className = "toast-title";
    const percentEl = document.createElement("span");
    percentEl.className = "toast-percent";
    percentEl.textContent = "0%";
    row.append(titleEl, percentEl);
    const bar = document.createElement("progress");
    bar.max = 100;
    bar.value = 0;
    const detail = document.createElement("span");
    detail.className = "toast-detail";
    const actions = document.createElement("div");
    actions.className = "toast-actions";
    const pauseBtn = document.createElement("button");
    pauseBtn.type = "button";
    pauseBtn.textContent = "Pause";
    const cancelBtn = document.createElement("button");
    cancelBtn.type = "button";
    cancelBtn.className = "danger";
    cancelBtn.textContent = "Cancel";
    actions.append(pauseBtn, cancelBtn);
    toast.append(row, bar, detail, actions);
    toasts.append(toast);
    const setTitle = (value) => {
      titleEl.textContent = value;
      bar.setAttribute("aria-label", value);
    };
    pauseBtn.addEventListener("click", onPause);
    cancelBtn.addEventListener("click", onCancel);
    setTitle(title);
    return {
      toast,
      setTitle,
      update(loaded, total) {
        const pct = total > 0 ? Math.min(100, Math.round((loaded / total) * 100)) : 0;
        percentEl.textContent = `${pct}%`;
        bar.value = pct;
        detail.textContent = `${formatBytes(Math.min(loaded, total))} of ${formatBytes(total)}`;
      },
      setPaused(paused) {
        pauseBtn.textContent = paused ? "Resume" : "Pause";
      },
    };
  };

  const CHUNK_SIZE = 1024 * 1024;

  const uploadFiles = (files, destPath) => {
    const list = Array.from(files || []);
    if (!list.length) return;
    const totalBytes = list.reduce((sum, file) => sum + file.size, 0);
    const uploadId = crypto.randomUUID
      ? crypto.randomUUID()
      : `${Date.now()}-${Math.random().toString(36).slice(2)}`;
    const state = {
      index: 0,
      offset: 0,
      completed: 0,
      paused: false,
      canceled: false,
      xhr: null,
    };
    const label = () =>
      list.length === 1 ? list[0].name : `${state.index + 1} of ${list.length}`;
    const progress = uploadToast(
      list.length === 1 ? `Uploading ${list[0].name}…` : `Uploading 1 of ${list.length}…`,
      { onPause: () => togglePause(), onCancel: () => cancel() },
    );
    progress.update(0, totalBytes);

    const setTitle = () => {
      progress.setTitle(
        state.paused ? `Paused · ${label()}` : `Uploading ${label()}…`,
      );
    };

    const finishUrl = (key, message) => {
      const target = new URL("/", location.origin);
      if (destPath) target.searchParams.set("path", destPath);
      target.searchParams.set(key, message);
      location.href = target;
    };

    const cleanup = () => {
      fetch("/upload/cancel", {
        method: "POST",
        headers: { "Content-Type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({ upload_id: uploadId, path: destPath }),
        keepalive: true,
      }).catch(() => {});
    };

    const fail = (message) => {
      if (state.canceled) return;
      state.canceled = true;
      if (state.xhr) state.xhr.abort();
      cleanup();
      progress.toast.remove();
      if (state.index > 0) {
        const kept = `${state.index} file${state.index === 1 ? "" : "s"} kept`;
        finishUrl("err", `${message} · ${kept}`);
      } else {
        showToast("err", message);
      }
    };

    const cancel = () => {
      if (state.canceled) return;
      state.canceled = true;
      if (state.xhr) state.xhr.abort();
      cleanup();
      progress.toast.remove();
      if (state.index > 0) {
        const kept = `${state.index} file${state.index === 1 ? "" : "s"} kept`;
        finishUrl("msg", `Upload canceled · ${kept}`);
      } else {
        showToast("", "Upload canceled");
      }
    };

    const pause = () => {
      state.paused = true;
      progress.setPaused(true);
      setTitle();
      progress.update(state.completed + state.offset, totalBytes);
    };

    const resume = () => {
      state.paused = false;
      progress.setPaused(false);
      setTitle();
      sendChunk();
    };

    const togglePause = () => {
      if (state.canceled) return;
      if (state.paused) resume();
      else pause();
    };

    const sendChunk = () => {
      if (state.paused || state.canceled) return;
      const file = list[state.index];
      if (!file) {
        progress.toast.remove();
        const count = list.length === 1 ? "file" : "files";
        finishUrl(
          "msg",
          `Uploaded ${list.length} ${count} (${formatBytes(totalBytes)})`,
        );
        return;
      }
      const end = Math.min(state.offset + CHUNK_SIZE, file.size);
      const last = end >= file.size;
      const body = new FormData();
      body.append("upload_id", uploadId);
      body.append("path", destPath);
      body.append("name", file.name);
      body.append("index", String(state.index));
      body.append("offset", String(state.offset));
      body.append("last", last ? "1" : "0");
      body.append("chunk", file.slice(state.offset, end), file.name);
      setTitle();

      const xhr = new XMLHttpRequest();
      state.xhr = xhr;
      xhr.open("POST", "/upload/chunk");
      xhr.setRequestHeader("Accept", "application/json");
      xhr.upload.addEventListener("progress", (event) => {
        if (state.paused || state.canceled) return;
        const current = Math.min(event.loaded, end - state.offset);
        progress.update(state.completed + state.offset + current, totalBytes);
      });
      xhr.addEventListener("load", () => {
        state.xhr = null;
        if (state.canceled) return;
        let data = null;
        try {
          data = JSON.parse(xhr.responseText);
        } catch {}
        if (!(xhr.status >= 200 && xhr.status < 300 && data && data.ok)) {
          fail((data && data.message) || `Upload failed${xhr.status ? ` (${xhr.status})` : ""}`);
          return;
        }
        state.offset = end;
        if (last) {
          state.completed += file.size;
          state.offset = 0;
          state.index++;
        }
        if (state.paused) {
          progress.update(state.completed + state.offset, totalBytes);
          return;
        }
        sendChunk();
      });
      xhr.addEventListener("error", () => {
        state.xhr = null;
        if (!state.canceled) fail("Upload failed");
      });
      xhr.addEventListener("abort", () => {
        state.xhr = null;
      });
      xhr.send(body);
    };

    sendChunk();
  };

  const startUpload = (destPath) => {
    pendingUploadPath = destPath;
    uploadInput.value = "";
    uploadInput.click();
  };

  uploadInput.addEventListener("change", () => {
    if (!uploadInput.files.length) return;
    const files = Array.from(uploadInput.files);
    uploadInput.value = "";
    uploadFiles(files, pendingUploadPath);
  });

  const openNewFolder = (destPath) => {
    const name = newDlg.querySelector('[name="name"]');
    name.value = "";
    newDlg.querySelector('[name="path"]').value = destPath;
    newDlg.showModal();
    name.focus();
  };

  const openRename = (target) => {
    const form = renameDlg.querySelector("form");
    form.querySelector('[name="path"]').value = target.dataset.rel;
    renameDlg.querySelector(".item-name").textContent = target.dataset.rel;
    const name = form.querySelector('[name="name"]');
    name.value = target.dataset.name;
    renameDlg.showModal();
    name.focus();
    name.select();
  };

  const searchInput = document.querySelector('form.search input[name="q"]');
  const tbody = document.querySelector("tbody");
  const previewEl = document.querySelector(".preview");
  const searchResultsTable = document.querySelector("table.search-results");
  const syncSearchView = () => {
    if (!previewEl) return;
    const active = !!searchInput.value.trim();
    previewEl.hidden = active;
    if (searchResultsTable) searchResultsTable.hidden = !active;
  };
  const listUrl = (rel) => rel ? `/?${new URLSearchParams({ path: rel })}` : "/";
  const downloadUrl = (rel) => `/download?${new URLSearchParams({ path: rel })}`;
  const previewUrl = (rel) => `/?${new URLSearchParams({ preview: rel })}`;
  const crumbsEl = document.querySelector(".crumbs");
  const updateCrumbs = () => {
    crumbsEl.textContent = "";
    const addCrumb = (label, url) => {
      const a = document.createElement("a");
      a.href = url;
      a.textContent = label;
      crumbsEl.append(a);
    };
    addCrumb("Home", "/");
    let acc = "";
    for (const segment of path.split("/").filter(Boolean)) {
      const sep = document.createElement("span");
      sep.textContent = "/";
      crumbsEl.append(sep);
      acc = acc ? `${acc}/${segment}` : segment;
      addCrumb(segment, listUrl(acc));
    }
  };
  const sortHeaders = Array.from(document.querySelectorAll("th[data-sort]"));
  let sortKey = null;
  let sortDir = null;
  const compareNames = (a, b) => {
    const al = (a.dataset.name || "").toLowerCase();
    const bl = (b.dataset.name || "").toLowerCase();
    if (al !== bl) return al < bl ? -1 : 1;
    const an = a.dataset.name || "";
    const bn = b.dataset.name || "";
    return an < bn ? -1 : an > bn ? 1 : 0;
  };
  const sortValue = (row, key) => {
    const raw = key === "size" ? row.dataset.size : row.dataset.mtime;
    if (!raw) return null;
    const value = Number(raw);
    return Number.isFinite(value) ? value : null;
  };
  const sortRows = () => {
    const rows = itemRows();
    if (!sortKey || !sortDir) {
      rows.sort((a, b) => Number(a.dataset.order) - Number(b.dataset.order));
    } else {
      const direction = sortDir === "asc" ? 1 : -1;
      rows.sort((a, b) => {
        const aDir = a.dataset.dir === "true" ? 0 : 1;
        const bDir = b.dataset.dir === "true" ? 0 : 1;
        if (aDir !== bDir) return aDir - bDir;
        if (sortKey === "name") {
          const result = compareNames(a, b);
          if (result) return result * direction;
        } else {
          const av = sortValue(a, sortKey);
          const bv = sortValue(b, sortKey);
          if (av !== bv) {
            if (av == null) return 1;
            if (bv == null) return -1;
            return (av < bv ? -1 : 1) * direction;
          }
        }
        const byName = compareNames(a, b);
        if (byName) return byName;
        return Number(a.dataset.order) - Number(b.dataset.order);
      });
    }
    for (const r of rows) tbody.append(r);
  };
  sortHeaders.forEach((th) => {
    th.addEventListener("click", () => {
      const key = th.dataset.sort;
      if (sortKey !== key) {
        sortKey = key;
        sortDir = "asc";
      } else if (sortDir === "asc") {
        sortDir = "desc";
      } else {
        sortKey = null;
        sortDir = null;
      }
      sortHeaders.forEach((header) => {
        const active = header.dataset.sort === sortKey;
        header.setAttribute(
          "aria-sort",
          active ? (sortDir === "asc" ? "ascending" : "descending") : "none",
        );
      });
      sortRows();
    });
  });
  const renderParentRow = () => {
    if (!path) return;
    const tr = document.createElement("tr");
    tr.className = "parent";
    tr.dataset.rel = parentRel(path);
    const td = document.createElement("td");
    td.colSpan = 3;
    const link = document.createElement("a");
    link.href = listUrl(parentRel(path));
    link.draggable = false;
    link.textContent = "..";
    td.append(link);
    tr.append(td);
    tbody.append(tr);
  };
  const renderResults = (data) => {
    tbody.textContent = "";
    renderParentRow();
    if (!data.entries.length) {
      const tr = document.createElement("tr");
      const td = document.createElement("td");
      td.colSpan = 3;
      td.className = "empty";
      td.textContent = searchInput.value.trim() ? "No matches" : "This folder is empty";
      tr.append(td);
      tbody.append(tr);
    } else {
      let index = 0;
      for (const entry of data.entries) {
        const tr = document.createElement("tr");
        tr.className = "item";
        tr.dataset.rel = entry.rel;
        tr.dataset.name = entry.name;
        tr.dataset.dir = entry.is_dir ? "true" : "false";
        tr.dataset.archive = entry.archive ? "true" : "false";
        tr.dataset.download = entry.is_dir ? "" : downloadUrl(entry.rel);
        tr.dataset.order = String(index++);
        const nameTd = document.createElement("td");
        const link = document.createElement("a");
        link.href = entry.is_dir ? listUrl(entry.rel) : previewUrl(entry.rel);
        link.draggable = true;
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
    sortRows();
    selected.clear();
    row = null;
    syncSelection();
    hide();
    syncSearchView();
  };
  let searchSeq = 0;
  let searchAbort = null;
  let searchTimer = null;
  const liveSearch = async () => {
    if (searchTimer) {
      clearTimeout(searchTimer);
      searchTimer = null;
    }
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
  const scheduleSearch = () => {
    if (searchAbort) {
      searchAbort.abort();
      searchAbort = null;
    }
    searchSeq++;
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      searchTimer = null;
      liveSearch();
    }, 250);
  };
  if (searchInput) {
    searchInput.addEventListener("input", scheduleSearch);
    document.querySelector("form.search").addEventListener("submit", (event) => {
      event.preventDefault();
      liveSearch();
    });
  }

  const endDrag = (active) => {
    if (!drag) return;
    if (active) {
      suppressClick = true;
      setTimeout(() => { suppressClick = false; }, 0);
    }
    drag.box?.remove();
    document.body.classList.remove("drag-selecting");
    drag = null;
  };
  const updateDrag = (x, y) => {
    const left = Math.min(drag.startX, x);
    const right = Math.max(drag.startX, x);
    const top = Math.min(drag.startY, y);
    const bottom = Math.max(drag.startY, y);
    drag.box.style.left = `${left}px`;
    drag.box.style.top = `${top}px`;
    drag.box.style.width = `${right - left}px`;
    drag.box.style.height = `${bottom - top}px`;
    let changed = false;
    for (const { tr, rect } of drag.rows) {
      const hit =
        rect.left < right &&
        rect.right > left &&
        rect.top < bottom &&
        rect.bottom > top;
      const rel = tr.dataset.rel;
      const want = hit || drag.baseline.has(rel);
      if (want === selected.has(rel)) continue;
      if (want) selected.add(rel);
      else selected.delete(rel);
      changed = true;
    }
    if (changed) syncSelection();
  };
  document.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || e.pointerType !== "mouse" || !e.isPrimary) return;
    const target = e.target;
    if (
      target.closest?.(
        "input, textarea, select, button, summary, a, label, dialog, .ctx, .selection-bar, .top-menu, .toast, .preview",
      )
    ) {
      return;
    }
    drag = {
      pointerId: e.pointerId,
      startX: e.clientX,
      startY: e.clientY,
      active: false,
      baseline: new Set(selected),
    };
  });
  window.addEventListener("pointermove", (e) => {
    if (!drag || e.pointerId !== drag.pointerId) return;
    if ((e.buttons & 1) === 0) {
      endDrag(drag.active);
      return;
    }
    if (!drag.active) {
      if (Math.hypot(e.clientX - drag.startX, e.clientY - drag.startY) < 5) return;
      drag.active = true;
      drag.rows = itemRows().map((tr) => ({
        tr,
        rect: tr.getBoundingClientRect(),
      }));
      drag.box = document.createElement("div");
      drag.box.className = "drag-select-box";
      document.body.append(drag.box);
      document.body.classList.add("drag-selecting");
      hide();
      window.getSelection()?.removeAllRanges();
    }
    e.preventDefault();
    updateDrag(e.clientX, e.clientY);
  });
  window.addEventListener("pointerup", (e) => {
    if (drag && e.pointerId === drag.pointerId) endDrag(drag.active);
  });
  window.addEventListener("pointercancel", (e) => {
    if (drag && e.pointerId === drag.pointerId) endDrag(false);
  });
  window.addEventListener("blur", () => {
    if (drag) endDrag(drag.active);
  });
  const clearDropTarget = () => {
    if (!dropTarget) return;
    dropTarget.classList.remove("drop-target");
    dropTarget = null;
  };
  const SPRING_DELAY = 500;
  const SPRING_BOUNCE = 350;
  let spring = null;
  let springOpening = false;
  let lastDragPoint = null;
  const clearSpring = () => {
    if (!spring) return;
    clearTimeout(spring.timer);
    spring.target.classList.remove("spring-loading");
    spring = null;
  };
  const openFolderDuringDrag = async (rel) => {
    if (!dragItems || springOpening) return;
    springOpening = true;
    try {
      const endpoint = new URL("/search", location.origin);
      endpoint.searchParams.set("path", rel);
      const response = await fetch(endpoint);
      if (!response.ok || !dragItems) return;
      const data = await response.json();
      if (!dragItems) return;
      clearDropTarget();
      if (dragSourceRow?.isConnected) {
        if (!dragKeep) {
          dragKeep = document.createElement("table");
          dragKeep.className = "drag-keep";
          dragKeep.append(document.createElement("tbody"));
          document.body.append(dragKeep);
        }
        dragSourceRow.classList.remove("item", "dragging", "selected", "drop-target");
        dragKeep.tBodies[0].append(dragSourceRow);
      }
      if (searchTimer) {
        clearTimeout(searchTimer);
        searchTimer = null;
      }
      if (searchAbort) {
        searchAbort.abort();
        searchAbort = null;
      }
      searchSeq++;
      path = rel;
      wrap.dataset.path = path;
      searchInput.value = "";
      document
        .querySelectorAll('form.search [name="path"], #upload-form [name="path"]')
        .forEach((input) => { input.value = path; });
      updateCrumbs();
      history.replaceState(null, "", listUrl(path));
      renderResults(data);
      requestAnimationFrame(() => {
        if (!dragItems || !lastDragPoint) return;
        const el = document.elementFromPoint(lastDragPoint.x, lastDragPoint.y);
        const target = springRow(el?.closest?.('tr.item[data-dir="true"], tr.parent'));
        if (target) {
          clearDropTarget();
          target.classList.add("drop-target");
          dropTarget = target;
          startSpring(target);
        }
      });
    } catch (error) {
      console.error(error);
    } finally {
      springOpening = false;
    }
  };
  const startSpring = (target) => {
    if (springOpening) return;
    if (spring && spring.target === target) return;
    clearSpring();
    const rel = target.dataset.rel;
    const timer = setTimeout(() => {
      if (!spring || spring.target !== target) return;
      target.classList.add("spring-loading");
      spring.timer = setTimeout(() => {
        spring = null;
        target.classList.remove("spring-loading");
        openFolderDuringDrag(rel);
      }, SPRING_BOUNCE);
    }, SPRING_DELAY);
    spring = { target, timer };
  };
  const endItemDrag = () => {
    document.querySelectorAll("tr.item.dragging").forEach((r) => r.classList.remove("dragging"));
    if (dragSourceRow) {
      dragSourceRow.remove();
      dragSourceRow = null;
    }
    if (dragKeep) {
      dragKeep.remove();
      dragKeep = null;
    }
    clearDropTarget();
    clearSpring();
    dragItems = null;
  };
  const canDrop = (dst) => {
    if (!dragItems) return false;
    return dragItems.sources.every(({ rel, isDir }) => {
      if (rel === dst) return false;
      if (isDir && dst.startsWith(`${rel}/`)) return false;
      return parentRel(rel) !== dst;
    });
  };
  const springRow = (target) =>
    target && (target.classList.contains("parent") || canDrop(target.dataset.rel))
      ? target
      : null;
  document.addEventListener("dragstart", (e) => {
    if (drag) {
      e.preventDefault();
      return;
    }
    const tr = e.target.closest?.("tr.item");
    if (!tr || !e.target.closest?.("tr.item a")) return;
    e.target.closest("a").addEventListener("dragend", () => {
      if (dragItems) endItemDrag();
    }, { once: true });
    const targets = selected.has(tr.dataset.rel)
      ? itemRows().filter((r) => selected.has(r.dataset.rel))
      : [tr];
    dragSourceRow = tr;
    dragItems = {
      sources: targets.map((r) => ({ rel: r.dataset.rel, isDir: r.dataset.dir === "true" })),
    };
    for (const target of targets) target.classList.add("dragging");
    const ghost = document.createElement("div");
    ghost.className = `drag-ghost${targets.every((r) => r.dataset.dir === "true") ? " dir" : ""}`;
    ghost.textContent = targets.length === 1 ? targets[0].dataset.name : `${targets.length} items`;
    document.body.append(ghost);
    e.dataTransfer.setDragImage(ghost, 14, 15);
    setTimeout(() => ghost.remove());
    e.dataTransfer.effectAllowed = "move";
    e.dataTransfer.setData(
      "application/x-filemanager-paths",
      JSON.stringify(dragItems.sources.map((source) => source.rel)),
    );
    e.dataTransfer.setData(
      "text/plain",
      dragItems.sources.map((source) => source.rel.split("/").pop()).join("\n"),
    );
  });
  document.addEventListener("dragend", () => {
    if (dragItems) endItemDrag();
    else clearSpring();
  });
  document.addEventListener("dragleave", (e) => {
    if (!dragItems || e.relatedTarget) return;
    if (e.clientX > 0 && e.clientY > 0 && e.clientX < innerWidth && e.clientY < innerHeight) return;
    clearDropTarget();
    clearSpring();
  });
  document.addEventListener("dragover", (e) => {
    if (!dragItems) return;
    e.preventDefault();
    lastDragPoint = { x: e.clientX, y: e.clientY };
    const target = springRow(e.target.closest?.('tr.item[data-dir="true"], tr.parent'));
    e.dataTransfer.dropEffect = target ? "move" : "none";
    if (!target) {
      clearDropTarget();
      clearSpring();
      return;
    }
    if (dropTarget !== target) {
      clearDropTarget();
      target.classList.add("drop-target");
      dropTarget = target;
    }
    startSpring(target);
  });
  document.addEventListener("drop", (e) => {
    if (!dragItems) return;
    e.preventDefault();
    const target = e.target.closest?.('tr.item[data-dir="true"], tr.parent');
    const ok = !!target && canDrop(target.dataset.rel);
    clearSpring();
    if (!ok) {
      clearDropTarget();
      endItemDrag();
      return;
    }
    const srcPaths = JSON.stringify(dragItems.sources.map((source) => source.rel));
    const dstDir = target.dataset.rel;
    endItemDrag();
    submitTransfer("move", srcPaths, dstDir);
  });
  document.addEventListener("click", (e) => {
    if (!suppressClick) return;
    suppressClick = false;
    e.preventDefault();
    e.stopPropagation();
  }, true);
  document.addEventListener("contextmenu", (e) => {
    if (e.target.closest("input, select, textarea, dialog, .preview")) return;
    e.preventDefault();
    row = e.target.closest("tr.item");
    if (!row || !selected.has(row.dataset.rel)) {
      selected.clear();
      syncSelection();
    }
    const targets = targetsFor(row);
    const single = targets.length === 1 ? targets[0] : null;
    const isDir = !!single && single.dataset.dir === "true";
    const archive = !!row && row.dataset.dir !== "true" && row.dataset.archive === "true";
    const folderTarget = !row || isDir;
    compressSub.hidden = true;
    compressGroup.hidden = targets.length === 0;
    uploadBtn.hidden = !folderTarget;
    newBtn.hidden = !folderTarget;
    copyBtn.hidden = targets.length === 0;
    moveBtn.hidden = targets.length === 0;
    renameBtn.hidden = !single;
    extractBtn.hidden = !archive;
    downloadLink.hidden = !single || isDir;
    deleteBtn.hidden = targets.length === 0;
    place(e.clientX, e.clientY);
  });
  document.addEventListener("click", (e) => {
    const tr = e.target.closest("tr.item, tr.parent");
    if (tr?.classList.contains("item") && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      const rel = tr.dataset.rel;
      if (selected.has(rel)) selected.delete(rel);
      else selected.add(rel);
      syncSelection();
      hide();
      return;
    }
    if (
      tr &&
      !e.shiftKey &&
      !e.altKey &&
      !e.target.closest("a, button, input, label")
    ) {
      const link = tr.querySelector("a[href]");
      if (link) {
        location.href = link.href;
        return;
      }
    }
    if (!ctx.contains(e.target)) hide();
    if (!barCompress.contains(e.target)) barCompressFormats.hidden = true;
    if (topMenu.open && !topMenu.contains(e.target)) topMenu.open = false;
    if (selected.size && !e.target.closest(".selection-bar, .ctx, dialog, .top-menu")) clearSelection();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      hide();
      compressSub.hidden = true;
      barCompressFormats.hidden = true;
      topMenu.open = false;
      if (selected.size) clearSelection();
    }
  });
  window.addEventListener("resize", hide);

  ctx.addEventListener("click", (e) => {
    const btn = e.target.closest("[data-act], [data-compress]");
    if (!btn) return;
    e.preventDefault();
    if (btn.dataset.compress) {
      const format = btn.dataset.compress;
      const dstDir = row ? parentRel(row.dataset.rel) : path;
      hide();
      compress(format, targetsFor(row), dstDir);
      return;
    }
    const act = btn.dataset.act;
    if (act === "compress-menu") {
      compressSub.hidden = !compressSub.hidden;
      if (!compressSub.hidden) {
        compressSub.classList.remove("flip", "flip-y");
        const rect = compressSub.getBoundingClientRect();
        if (rect.right > innerWidth - 8) compressSub.classList.add("flip");
        if (rect.bottom > innerHeight - 8) compressSub.classList.add("flip-y");
      }
      return;
    }
    hide();
    if (act === "upload") {
      startUpload(targetPath());
    } else if (act === "new-folder") {
      openNewFolder(targetPath());
    } else if (act === "copy" || act === "move") {
      openTransfer(act, targetsFor(row));
    } else if (act === "rename" && row) {
      openRename(row);
    } else if (act === "extract" && row && row.dataset.archive === "true") {
      openExtract(row);
    } else if (act === "download" && row) {
      window.location.href = row.dataset.download;
    } else if (act === "delete") {
      openDelete(targetsFor(row));
    }
  });

  selectionBar.addEventListener("click", (e) => {
    const formatBtn = e.target.closest("[data-compress]");
    if (formatBtn) {
      barCompressFormats.hidden = true;
      const targets = itemRows().filter((r) => selected.has(r.dataset.rel));
      compress(formatBtn.dataset.compress, targets, path);
      return;
    }
    if (e.target.closest("#bar-compress-btn")) {
      barCompressFormats.hidden = !barCompressFormats.hidden;
      return;
    }
    const btn = e.target.closest("[data-bulk]");
    if (!btn) return;
    const act = btn.dataset.bulk;
    if (act === "clear") { clearSelection(); return; }
    const targets = itemRows().filter((r) => selected.has(r.dataset.rel));
    if (act === "copy" || act === "move") openTransfer(act, targets);
    else if (act === "delete") openDelete(targets);
  });

  const reindex = async () => {
    try {
      const response = await fetch("/reindex", { method: "POST" });
      if (!response.ok) throw new Error("request failed");
      const data = await response.json();
      showToast(
        data.ok ? "ok" : "err",
        data.message || (data.ok ? "Index rebuild started" : "Could not rebuild index"),
      );
    } catch {
      showToast("err", "Could not rebuild index");
    }
  };

  topMenu.querySelectorAll("[data-top]").forEach((btn) => {
    btn.addEventListener("click", () => {
      topMenu.open = false;
      const act = btn.dataset.top;
      if (act === "upload") startUpload(path);
      else if (act === "new-folder") openNewFolder(path);
      else if (act === "reindex") reindex();
    });
  });

  document.querySelectorAll("[data-close]").forEach((btn) => {
    btn.addEventListener("click", () => btn.closest("dialog").close());
  });

  document.querySelectorAll(".toast").forEach((toast) => {
    toast.addEventListener("click", () => dismissToast(toast));
    setTimeout(() => dismissToast(toast), 4000);
  });

  const mdToggle = document.getElementById("md-toggle");
  if (mdToggle) {
    const preview = mdToggle.closest(".preview");
    const raw = preview.querySelector(".preview-code");
    const rendered = preview.querySelector(".preview-markdown");
    mdToggle.addEventListener("click", () => {
      if (!raw || !rendered) return;
      const showRendered = rendered.hidden;
      raw.hidden = showRendered;
      rendered.hidden = !showRendered;
      mdToggle.textContent = showRendered ? "Raw" : "Preview";
      mdToggle.title = showRendered ? "View raw text" : "Render markdown";
      mdToggle.setAttribute("aria-pressed", String(showRendered));
    });
  }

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
    uploadFiles(files, path);
  });
})();
