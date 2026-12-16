// A small but real app running on React 19 through `rendrix-react-adapter`.
//
// The adapter's host config drives Rendrix's real DOM from `react-reconciler`; there is no
// `react-dom` and no browser. This file is idiomatic React — hooks, fragments, controlled
// inputs, keys, Suspense-free async state — so it doubles as the end-to-end proof that the
// host config covers what app code actually uses: an async fetch of a bundled asset, a
// filtered list, a detail pane, and a validated form that mutates the list.
//
// The one line below the header is what makes the adapter's JSX runtime addressable: the
// CLI pins `jsxImportSource` to `rendrix` (the engine's direct-DOM runtime), and a per-file
// `@jsxImportSource` pragma overrides it for this file.
/** @jsxImportSource rendrix-react-adapter */
import { render, useState, useEffect, useMemo } from "rendrix-react-adapter";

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

function ContactList(props: {
  contacts: Contact[];
  selectedId: string | null;
  onSelect: (id: string) => void;
}) {
  return (
    <ul id="list" aria-label="Contacts">
      {props.contacts.map((contact) => (
        <li
          key={contact.id}
          className={contact.id === props.selectedId ? "contact selected" : "contact"}
          data-id={contact.id}
          onClick={() => props.onSelect(contact.id)}
        >
          <span className="avatar">{contact.name.slice(0, 1)}</span>
          <span className="who">
            <strong className="contact-name">{contact.name}</strong>
            <span className="contact-meta">{contact.role} · {contact.company}</span>
          </span>
        </li>
      ))}
    </ul>
  );
}

function ContactDetail(props: { contact: Contact; onDelete: (id: string) => void }) {
  const contact = props.contact;
  return (
    <article id="detail" aria-live="polite">
      <header className="detail-head">
        <div>
          <h2 id="detail-name">{contact.name}</h2>
          <p id="detail-meta" className="muted">{contact.role} · {contact.company}</p>
        </div>
        <button id="delete" className="ghost" onClick={() => props.onDelete(contact.id)}>
          Delete
        </button>
      </header>
      <p id="detail-email" className="email">{contact.email}</p>
      <ul id="detail-tags" className="tags">
        {contact.tags.map((tag) => (
          <li key={tag} className="tag">{tag}</li>
        ))}
      </ul>
      <p id="detail-note">{contact.note}</p>
    </article>
  );
}

function ContactForm(props: { onSubmit: (draft: Draft) => void }) {
  const [draft, setDraft] = useState<Draft>(EMPTY);
  const [touched, setTouched] = useState(false);
  const error = draftError(draft);
  const change = (field: keyof Draft) => (event: any) => {
    setTouched(true);
    setDraft({ ...draft, [field]: event.target.value });
  };

  return (
    <form
      id="form"
      onSubmit={(event: any) => {
        event.preventDefault();
        setTouched(true);
        if (error) return;
        props.onSubmit(draft);
        setDraft(EMPTY);
        setTouched(false);
      }}
    >
      <h3>New contact</h3>
      <div className="row">
        <input
          id="form-name"
          placeholder="Full name"
          value={draft.name}
          onChange={change("name")}
        />
        <input
          id="form-email"
          placeholder="name@host.tld"
          value={draft.email}
          onChange={change("email")}
        />
      </div>
      <div className="row">
        <input
          id="form-role"
          placeholder="Role (optional)"
          value={draft.role}
          onChange={change("role")}
        />
        <button id="form-submit" type="submit">Add contact</button>
      </div>
      <p id="form-error" className="error" role="alert">{touched ? error : ""}</p>
    </form>
  );
}

function App() {
  const [contacts, setContacts] = useState<Contact[] | null>(null);
  const [error, setError] = useState("");
  const [attempt, setAttempt] = useState(0);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [added, setAdded] = useState(0);

  useEffect(() => {
    let live = true;
    setContacts(null);
    setError("");
    loadContacts()
      .then((list) => {
        if (!live) return;
        setContacts(list);
        setSelectedId(list.length ? list[0].id : null);
      })
      .catch((reason) => {
        if (!live) return;
        setContacts([]);
        setError(String(reason && reason.message ? reason.message : reason));
      });
    return () => {
      live = false;
    };
  }, [attempt]);

  const matches = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return contacts ?? [];
    return (contacts ?? []).filter((contact) =>
      [contact.name, contact.role, contact.company, contact.tags.join(" ")]
        .join(" ")
        .toLowerCase()
        .includes(needle),
    );
  }, [contacts, query]);

  // The detail pane follows the filtered list: a filter that hides the current selection
  // falls back to the first match instead of showing a contact that is no longer on screen.
  const selected = matches.find((contact) => contact.id === selectedId) ?? matches[0] ?? null;

  const addContact = (draft: Draft) => {
    const next: Contact = {
      id: `new-${added + 1}`,
      name: draft.name.trim(),
      email: draft.email.trim(),
      role: draft.role.trim() || "New",
      company: "Added here",
      tags: ["new"],
      note: "Added through the form in this session.",
    };
    setAdded(added + 1);
    setContacts([...(contacts ?? []), next]);
    setSelectedId(next.id);
    setQuery("");
  };

  const deleteContact = (id: string) => {
    const rest = (contacts ?? []).filter((contact) => contact.id !== id);
    setContacts(rest);
    setSelectedId(rest.length ? rest[0].id : null);
  };

  return (
    <main id="app">
      <header className="top">
        <h1>Contacts</h1>
        <p id="count" className="muted">
          {contacts === null
            ? "loading"
            : `${matches.length} of ${contacts.length} shown`}
        </p>
        <input
          id="search"
          type="search"
          placeholder="Filter by name, role or tag"
          value={query}
          onChange={(event: any) => setQuery(event.target.value)}
        />
      </header>

      <section className="panes">
        <aside className="list-pane">
          {contacts === null ? (
            <p id="status" className="muted">Fetching contacts…</p>
          ) : error ? (
            <div id="status" className="error">
              Could not load contacts: {error}
              <button id="retry" className="ghost" onClick={() => setAttempt(attempt + 1)}>
                Retry
              </button>
            </div>
          ) : matches.length === 0 ? (
            <p id="status" className="muted">No contact matches “{query}”.</p>
          ) : (
            <ContactList contacts={matches} selectedId={selected ? selected.id : null} onSelect={setSelectedId} />
          )}
        </aside>

        <section className="detail-pane">
          {selected ? (
            <ContactDetail contact={selected} onDelete={deleteContact} />
          ) : (
            <p id="detail" className="muted">Select a contact.</p>
          )}
          <ContactForm onSubmit={addContact} />
        </section>
      </section>
    </main>
  );
}

render(<App />, document.getElementById("root") as HTMLElement);
