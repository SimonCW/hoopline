/* Accessible name suggestions. A fuzzy match is never selected without consent.
 *
 * Each `[data-name-search]` root is one combobox. The sign-in page renders the
 * combobox on the server. An admin card renders a `<select>` as the fallback
 * without JavaScript; this script replaces it with a combobox and a hidden
 * input that submits the selected member ID. Roots that HTMX swaps in are
 * enhanced through `htmx.onLoad`.
 */
(() => {
    const normalize = value => value.normalize("NFKD").replace(/\p{M}/gu, "").toLocaleLowerCase().trim();

    // Edit distance with adjacent transpositions, for small spelling errors.
    function distance(left, right) {
        const rows = Array.from({ length: left.length + 1 }, (_, i) => [i]);
        rows[0] = Array.from({ length: right.length + 1 }, (_, i) => i);
        for (let i = 1; i <= left.length; i += 1) {
            for (let j = 1; j <= right.length; j += 1) {
                rows[i][j] = Math.min(rows[i - 1][j] + 1, rows[i][j - 1] + 1, rows[i - 1][j - 1] + (left[i - 1] === right[j - 1] ? 0 : 1));
                if (i > 1 && j > 1 && left[i - 1] === right[j - 2] && left[i - 2] === right[j - 1]) {
                    rows[i][j] = Math.min(rows[i][j], rows[i - 2][j - 2] + 1);
                }
            }
        }
        return rows[left.length][right.length];
    }

    function score(name, query) {
        if (name === query) return 0;
        if (name.startsWith(query)) return 10 + name.length / 100;
        const position = name.indexOf(query);
        if (position >= 0) return 20 + position;
        let cursor = 0;
        for (const character of name) { if (character === query[cursor]) cursor += 1; }
        if (cursor === query.length) return 50 + name.length - query.length;
        if (query.length < 3) return Infinity;
        const edits = Math.min(...[name, ...name.split(/\s+/)].map(word => distance(word, query)));
        return edits <= (query.length >= 6 ? 2 : 1) ? 100 + edits : Infinity;
    }

    // Replace a fallback <select> with the combobox markup. IDs derive from the
    // select ID, which contains the game ID, so each card has unique IDs.
    function buildFromSelect(root, select) {
        const base = select.id;
        const input = document.createElement("input");
        input.type = "text";
        input.id = base;
        input.setAttribute("role", "combobox");
        input.setAttribute("aria-autocomplete", "list");
        input.setAttribute("aria-controls", `${base}-matches`);
        input.setAttribute("aria-expanded", "false");
        input.setAttribute("aria-describedby", `${base}-status`);
        input.autocomplete = "off";
        input.spellcheck = false;
        input.maxLength = 64;
        input.required = true;
        input.placeholder = root.dataset.placeholder || "";
        input.dataset.searchInput = "";

        const list = document.createElement("ul");
        list.id = `${base}-matches`;
        list.className = "member-matches";
        list.setAttribute("role", "listbox");
        list.setAttribute("aria-label", root.dataset.listLabel || "");
        list.hidden = true;
        list.dataset.searchList = "";
        for (const option of select.options) {
            if (!option.value) continue;
            const item = document.createElement("li");
            item.id = `${base}-option-${option.value}`;
            item.setAttribute("role", "option");
            item.tabIndex = -1;
            item.setAttribute("aria-selected", "false");
            item.dataset.userId = option.value;
            item.dataset.name = option.textContent;
            item.textContent = option.textContent;
            item.hidden = true;
            list.append(item);
        }

        const value = document.createElement("input");
        value.type = "hidden";
        value.name = select.name;
        value.dataset.searchValue = "";

        const status = document.createElement("p");
        status.id = `${base}-status`;
        status.className = "muted";
        status.setAttribute("role", "status");
        status.setAttribute("aria-live", "polite");
        status.dataset.searchStatus = "";

        // The select stays in the page for reference, but it is not submitted.
        select.id = `${base}-fallback`;
        select.disabled = true;
        select.hidden = true;
        select.removeAttribute("name");
        root.append(value, input, list, status);
    }

    function enhance(root) {
        if (root.dataset.nameSearchReady) return;
        const fallback = root.querySelector("select[data-search-fallback]");
        if (fallback) buildFromSelect(root, fallback);
        const input = root.querySelector("[data-search-input]");
        const list = root.querySelector("[data-search-list]");
        const selectedUser = root.querySelector("[data-search-value]");
        const status = root.querySelector("[data-search-status]");
        if (!input || !list || !selectedUser || !status) return;
        root.dataset.nameSearchReady = "true";
        // Without JavaScript, the server accepts the typed name if it matches
        // exactly. With JavaScript, only an explicit selection is submitted.
        input.removeAttribute("name");
        const texts = root.dataset.none ? root.dataset : status.dataset;
        // The admin form must submit a member ID; typed text alone is not enough.
        const requireSelection = root.dataset.requireSelection !== undefined;
        const options = [...list.querySelectorAll("[data-name]")];
        let matches = [];
        let active = -1;

        function setSelected(id) {
            selectedUser.value = id;
            if (requireSelection) {
                input.setCustomValidity(id ? "" : texts.required);
            } else {
                selectedUser.disabled = !id;
            }
        }

        function highlight(index) {
            active = index;
            options.forEach(option => option.setAttribute("aria-selected", "false"));
            if (active >= 0) {
                matches[active].setAttribute("aria-selected", "true");
                input.setAttribute("aria-activedescendant", matches[active].id);
                matches[active].scrollIntoView({ block: "nearest" });
            } else { input.removeAttribute("aria-activedescendant"); }
        }

        function close() {
            list.hidden = true;
            input.setAttribute("aria-expanded", "false");
            highlight(-1);
        }

        function update() {
            const query = normalize(input.value);
            matches = options.map(option => ({ option, score: score(normalize(option.dataset.name), query) }))
                .filter(match => Number.isFinite(match.score))
                .sort((left, right) => left.score - right.score || left.option.dataset.name.localeCompare(right.option.dataset.name))
                .slice(0, 8).map(match => match.option);
            options.forEach(option => { option.hidden = true; });
            matches.forEach(option => { option.hidden = false; list.append(option); });
            list.hidden = matches.length === 0;
            input.setAttribute("aria-expanded", String(matches.length > 0));
            highlight(-1);
            status.textContent = matches.length === 0 ? texts.none
                : matches.length === 1 ? texts.one
                    : texts.many.replace("{count}", String(matches.length));
        }

        function select(option) {
            input.value = option.dataset.name;
            setSelected(option.dataset.userId);
            input.focus({ preventScroll: true });
            close();
            status.textContent = texts.selected.replace("{name}", () => input.value);
        }

        setSelected(selectedUser.value);
        input.addEventListener("input", () => {
            setSelected("");
            update();
        });
        input.addEventListener("focus", update);
        input.addEventListener("keydown", event => {
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                event.preventDefault();
                if (list.hidden) update();
                if (matches.length) highlight(event.key === "ArrowDown" ? (active + 1) % matches.length : (active <= 0 ? matches.length : active) - 1);
            } else if (event.key === "Enter" && active >= 0 && !list.hidden) {
                event.preventDefault();
                select(matches[active]);
            } else if (event.key === "Escape") { close(); }
        });
        list.addEventListener("mousedown", event => { event.preventDefault(); });
        list.addEventListener("click", event => {
            const option = event.target.closest("[data-name]");
            if (option) select(option);
        });
        root.addEventListener("focusout", () => requestAnimationFrame(() => {
            // Keep the submit button in place between pointer-down and pointer-up.
            if (!input.form.contains(document.activeElement)) close();
        }));
        input.form.addEventListener("submit", close);
        const newMember = document.getElementById("new-member");
        if (root.dataset.offerNewMember !== undefined && newMember) {
            newMember.addEventListener("toggle", event => {
                if (event.target.open) {
                    const newName = document.getElementById("new-user-name");
                    if (!newName.value) newName.value = input.value.trim();
                }
            });
        }
    }

    function scan(element) {
        const roots = element.matches?.("[data-name-search]") ? [element] : [];
        roots.push(...element.querySelectorAll("[data-name-search]"));
        roots.forEach(enhance);
    }

    scan(document.documentElement);
    if (window.htmx) window.htmx.onLoad(scan);
})();
