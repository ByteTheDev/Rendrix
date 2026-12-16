// A small but real app running on SolidJS through `rendrix-solid-adapter`.
//
// Solid's fine-grained reactivity patches Rendrix's real DOM directly: `createResource` for
// the async fetch, `createSignal` for the selection and the form, `createMemo` for the
// filtered list, `Show`/`For`/`Switch` for control flow, and `createEffect` + `onCleanup`
// for the transient "added" toast. Nothing here is React-shaped: a component runs once, so
// every dynamic prop is an accessor and `h` re-reads it — the rule the adapter's README
// documents for apps without the Solid JSX compiler.
import {
  createSignal,
  createMemo,
  createEffect,
  createResource,
  onCleanup,
  For,
  Show,
  Switch,
  Match,
  render,
  h,
} from "rendrix-solid-adapter";

interface Contact {
  id: string;
  name: string;
  role: string;
  company: string;
  email: string;
  tags: string[];
  note: string;
}

interface Draft {
  name: string;
  email: string;
  role: string;
}

const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
const EMPTY: Draft = { name: "", email: "", role: "" };

async function loadContacts(): Promise<Contact[]> {
  const response = await fetch("data/contacts.json");
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  return (await response.json()) as Contact[];
}

function draftError(draft: Draft): string {
  if (draft.name.trim().length < 2) return "Name needs at least two characters";
  if (!EMAIL.test(draft.email.trim())) return "Email needs a name@host.tld shape";
  return "";
}

function App() {
  const [reload, setReload] = createSignal(0);
  const [data] = createResource(reload, loadContacts);

  const [selectedId, setSelectedId] = createSignal<string | null>(null);
  const [query, setQuery] = createSignal("");
  const [added, setAdded] = createSignal<Contact[]>([]);
  const [removed, setRemoved] = createSignal<string[]>([]);
  const [toast, setToast] = createSignal("");
  const [draft, setDraft] = createSignal<Draft>(EMPTY);
  const [submitted, setSubmitted] = createSignal(false);

  const all = createMemo(() =>
    [...(data() ?? []), ...added()].filter((contact) => removed().indexOf(contact.id) === -1),
  );

  const matches = createMemo(() => {
    const needle = query().trim().toLowerCase();
    if (!needle) return all();
    return all().filter((contact) =>
      [contact.name, contact.role, contact.company, contact.tags.join(" ")]
        .join(" ")
        .toLowerCase()
        .includes(needle),
    );
  });

  // The detail pane follows the filtered list: a filter that hides the selection falls back
  // to the first match instead of showing a contact that is no longer on screen.
  const selected = createMemo(() => matches().find((c) => c.id === selectedId()) ?? matches()[0] ?? null);

  createEffect(() => {
    const message = toast();
    if (!message) return;
    const timer = setTimeout(() => setToast(""), 1500);
    onCleanup(() => clearTimeout(timer));
  });

  const addContact = (event: any) => {
    event.preventDefault();
    setSubmitted(true);
    const value = draft();
    if (draftError(value)) return;
    const next: Contact = {
      id: `new-${added().length + 1}`,
      name: value.name.trim(),
      email: value.email.trim(),
      role: value.role.trim() || "New",
      company: "Added here",
      tags: ["new"],
      note: "Added through the form in this session.",
    };
    setAdded([...added(), next]);
    setSelectedId(next.id);
    setQuery("");
    setDraft(EMPTY);
    setSubmitted(false);
    setToast(`Added ${next.name}`);
  };

  const removeSelected = () => {
    const contact = selected();
    if (!contact) return;
    setRemoved([...removed(), contact.id]);
    setSelectedId(null);
    setToast(`Removed ${contact.name}`);
  };

  const contactRow = (contact: Contact) =>
    h(
      "li",
      {
        class: () => (contact.id === (selected() && selected()!.id) ? "contact selected" : "contact"),
        "data-id": contact.id,
        onClick: () => setSelectedId(contact.id),
      },
      h("span", { class: "avatar" }, contact.name.slice(0, 1)),
      h(
        "span",
        { class: "who" },
        h("strong", { class: "contact-name" }, contact.name),
        h("span", { class: "contact-meta" }, `${contact.role} · ${contact.company}`),
      ),
    );

  const detailPane = (contact: Contact) =>
    h(
      "article",
      { id: "detail", "aria-live": "polite" },
      h(
        "header",
        { class: "detail-head" },
        h(
          "div",
          null,
          h("h2", { id: "detail-name" }, contact.name),
          h("p", { id: "detail-meta", class: "muted" }, `${contact.role} · ${contact.company}`),
        ),
        h("button", { id: "delete", class: "ghost", onClick: removeSelected }, "Delete"),
      ),
      h("p", { id: "detail-email", class: "email" }, contact.email),
      h(
        "ul",
        { id: "detail-tags", class: "tags" },
        h(For, { each: contact.tags }, (tag: string) => h("li", { class: "tag" }, tag)),
      ),
      h("p", { id: "detail-note" }, contact.note),
    );

  return h(
    "main",
    { id: "app" },
    h(
      "header",
      { class: "top" },
      h("h1", null, "Contacts"),
      h("p", { id: "count", class: "muted" }, () =>
        data.loading ? "loading" : `${matches().length} of ${all().length} shown`,
      ),
      h("input", {
        id: "search",
        type: "search",
        placeholder: "Filter by name, role or tag",
        value: query,
        onInput: (event: any) => setQuery(event.target.value),
      }),
    ),
    h("p", { id: "toast", class: "toast", role: "status" }, toast),
    h(
      "section",
      { class: "panes" },
      h(
        "aside",
        { class: "list-pane" },
        h(
          Switch,
          null,
          h(
            Match,
            { when: () => data.loading },
            h("p", { id: "status", class: "muted" }, "Fetching contacts…"),
          ),
          h(
            Match,
            { when: () => data.error },
            h(
              "div",
              { id: "status", class: "error" },
              "Could not load contacts: ",
              () => String((data.error as any) && (data.error as any).message ? (data.error as any).message : data.error),
              h("button", { id: "retry", class: "ghost", onClick: () => setReload(reload() + 1) }, "Retry"),
            ),
          ),
          h(
            Match,
            { when: () => matches().length === 0 },
            h("p", { id: "status", class: "muted" }, () => `No contact matches “${query()}”.`),
          ),
          h(
            Match,
            { when: () => matches().length > 0 },
            h("ul", { id: "list", "aria-label": "Contacts" }, h(For, { each: matches }, contactRow)),
          ),
        ),
      ),
      h(
        "section",
        { class: "detail-pane" },
        h(
          Show,
          {
            when: selected,
            keyed: true,
            fallback: h("p", { id: "detail", class: "muted" }, "Select a contact."),
          },
          detailPane,
        ),
        h(
          "form",
          { id: "form", onSubmit: addContact },
          h("h3", null, "New contact"),
          h(
            "div",
            { class: "row" },
            h("input", {
              id: "form-name",
              placeholder: "Full name",
              value: () => draft().name,
              onInput: (event: any) => {
                setSubmitted(true);
                setDraft({ ...draft(), name: event.target.value });
              },
            }),
            h("input", {
              id: "form-email",
              placeholder: "name@host.tld",
              value: () => draft().email,
              onInput: (event: any) => {
                setSubmitted(true);
                setDraft({ ...draft(), email: event.target.value });
              },
            }),
          ),
          h(
            "div",
            { class: "row" },
            h("input", {
              id: "form-role",
              placeholder: "Role (optional)",
              value: () => draft().role,
              onInput: (event: any) => setDraft({ ...draft(), role: event.target.value }),
            }),
            h("button", { id: "form-submit", type: "submit" }, "Add contact"),
          ),
          h("p", { id: "form-error", class: "error", role: "alert" }, () => (submitted() ? draftError(draft()) : "")),
        ),
      ),
    ),
  );
}

// `h` nodes are Solid's `ExpandableNode` union; the adapter's `render` takes a component
// whose return type is that union, so the cast only widens the declared return type.
render(App as () => any, document.getElementById("root") as HTMLElement);
