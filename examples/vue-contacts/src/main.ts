// A small but real app running on Vue 3 through `rendrix-vue-adapter`.
//
// The adapter hands `@vue/runtime-core` a host implementation over Rendrix's real DOM, so
// this file is plain Composition API: `ref`/`computed` for state and derived values,
// `watch` with `onCleanup` for the transient toast, `provide`/`inject` for the favourites
// store, and `h()` render functions (the vendored runtime is runtime-only, so there is no
// template compiler — see the adapter README).
import {
  createApp,
  defineComponent,
  reactive,
  ref,
  computed,
  watch,
  provide,
  inject,
  h as vueH,
} from "rendrix-vue-adapter";

// Vue's `h` types take children as one array argument; these render helpers pass them
// variadically, which the runtime accepts (it slices `arguments` past the second).
const h = vueH as (type: any, props?: any, ...children: any[]) => any;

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
const FAVOURITES = Symbol("favourites");

async function loadContacts(): Promise<Contact[]> {
  const response = await fetch("data/contacts.json");
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  return (await response.json()) as Contact[];
}

function draftError(draft: Draft): string {
  if (draft.name.trim().length < 2) return "Name needs at least two characters";
  if (!EMAIL.test(draft.email.trim())) return "Name needs a name@host.tld email";
  return "";
}

const ListRow = defineComponent({
  name: "ListRow",
  props: {
    contact: { type: Object as () => Contact, required: true },
    selected: { type: Boolean, default: false },
  },
  emits: ["select"],
  setup(props, { emit }) {
    // A `reactive(Set)` keeps membership observable: `has()` inside a render tracks it.
    const favourites = inject(FAVOURITES) as Set<string>;

    return () =>
      h(
        "li",
        {
          class: `${props.selected ? "contact selected" : "contact"}${favourites.has(props.contact.id) ? " favourite" : ""}`,
          "data-id": props.contact.id,
          onClick: () => emit("select", props.contact.id),
        },
        h("span", { class: "avatar" }, props.contact.name.slice(0, 1)),
        h(
          "span",
          { class: "who" },
          h("strong", { class: "contact-name" }, props.contact.name),
          h("span", { class: "contact-meta" }, `${props.contact.role} · ${props.contact.company}`),
        ),
        h(
          "button",
          {
            class: favourites.has(props.contact.id) ? "star on" : "star",
            "aria-label": "Favourite",
            onClick: (event: Event) => {
              event.stopPropagation();
              if (favourites.has(props.contact.id)) favourites.delete(props.contact.id);
              else favourites.add(props.contact.id);
            },
          },
          favourites.has(props.contact.id) ? "★" : "☆",
        ),
      );
  },
});

const App = defineComponent({
  name: "App",
  setup() {
    const contacts = ref<Contact[] | null>(null);
    const error = ref("");
    const attempt = ref(0);
    const selectedId = ref<string | null>(null);
    const query = ref("");
    const toast = ref("");
    const draft = ref<Draft>({ ...EMPTY });
    const submitted = ref(false);
    const favourites = reactive(new Set<string>());
    provide(FAVOURITES, favourites);

    const load = async () => {
      contacts.value = null;
      error.value = "";
      try {
        const list = await loadContacts();
        contacts.value = list;
        selectedId.value = list.length ? list[0].id : null;
      } catch (reason: any) {
        contacts.value = [];
        error.value = String(reason && reason.message ? reason.message : reason);
      }
    };
    load();

    watch(attempt, load);

    // `watch` gives each run its own cleanup: the previous timer is cleared before the next
    // message or on unmount, so the toast never outlives the component.
    watch(toast, (message, _previous, onEffectCleanup) => {
      if (!message) return;
      const timer = setTimeout(() => { toast.value = ""; }, 1500);
      onEffectCleanup(() => clearTimeout(timer));
    });

    const matches = computed(() => {
      const needle = query.value.trim().toLowerCase();
      const list = contacts.value ?? [];
      if (!needle) return list;
      return list.filter((contact) =>
        [contact.name, contact.role, contact.company, contact.tags.join(" ")]
          .join(" ")
          .toLowerCase()
          .includes(needle),
      );
    });

    // The detail pane follows the filtered list: a filter that hides the selection falls
    // back to the first match instead of showing a contact that is no longer on screen.
    const selected = computed(() =>
      matches.value.find((contact) => contact.id === selectedId.value) ?? matches.value[0] ?? null,
    );

    const formError = computed(() => (submitted.value ? draftError(draft.value) : ""));

    const select = (id: string) => { selectedId.value = id; };

    const addContact = (event: Event) => {
      event.preventDefault();
      submitted.value = true;
      if (draftError(draft.value)) return;
      const value = draft.value;
      const next: Contact = {
        id: `new-${(contacts.value ?? []).length + 1}`,
        name: value.name.trim(),
        email: value.email.trim(),
        role: value.role.trim() || "New",
        company: "Added here",
        tags: ["new"],
        note: "Added through the form in this session.",
      };
      contacts.value = [...(contacts.value ?? []), next];
      selectedId.value = next.id;
      query.value = "";
      draft.value = { ...EMPTY };
      submitted.value = false;
      toast.value = `Added ${next.name}`;
    };

    const removeSelected = () => {
      const contact = selected.value;
      if (!contact) return;
      contacts.value = (contacts.value ?? []).filter((item) => item.id !== contact.id);
      selectedId.value = null;
      toast.value = `Removed ${contact.name}`;
    };

    const field = (key: keyof Draft) => (event: Event) => {
      submitted.value = true;
      draft.value = { ...draft.value, [key]: (event.target as HTMLInputElement).value };
    };

    const detail = (contact: Contact) =>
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
          contact.tags.map((tag) => h("li", { class: "tag", key: tag }, tag)),
        ),
        h("p", { id: "detail-note" }, contact.note),
      );

    return () =>
      h(
        "main",
        { id: "app" },
        h(
          "header",
          { class: "top" },
          h("h1", null, "Contacts"),
          h(
            "p",
            { id: "count", class: "muted" },
            contacts.value === null
              ? "loading"
              : `${matches.value.length} of ${(contacts.value ?? []).length} shown`,
          ),
          h("input", {
            id: "search",
            type: "search",
            placeholder: "Filter by name, role or tag",
            value: query.value,
            onInput: (event: Event) => { query.value = (event.target as HTMLInputElement).value; },
          }),
        ),
        h("p", { id: "toast", class: "toast", role: "status" }, toast.value),

        h(
          "section",
          { class: "panes" },
          h(
            "aside",
            { class: "list-pane" },
            contacts.value === null
              ? h("p", { id: "status", class: "muted" }, "Fetching contacts…")
              : error.value
                ? h(
                    "div",
                    { id: "status", class: "error" },
                    `Could not load contacts: ${error.value}`,
                    h("button", { id: "retry", class: "ghost", onClick: () => { attempt.value++; } }, "Retry"),
                  )
                : matches.value.length === 0
                  ? h("p", { id: "status", class: "muted" }, `No contact matches “${query.value}”.`)
                  : h(
                      "ul",
                      { id: "list", "aria-label": "Contacts" },
                      matches.value.map((contact) =>
                        h(ListRow, {
                          key: contact.id,
                          contact,
                          selected: selected.value ? selected.value.id === contact.id : false,
                          onSelect: select,
                        }),
                      ),
                    ),
          ),
          h(
            "section",
            { class: "detail-pane" },
            selected.value ? detail(selected.value) : h("p", { id: "detail", class: "muted" }, "Select a contact."),
            h(
              "form",
              { id: "form", onSubmit: addContact },
              h("h3", null, "New contact"),
              h(
                "div",
                { class: "row" },
                h("input", { id: "form-name", placeholder: "Full name", value: draft.value.name, onInput: field("name") }),
                h("input", { id: "form-email", placeholder: "name@host.tld", value: draft.value.email, onInput: field("email") }),
              ),
              h(
                "div",
                { class: "row" },
                h("input", { id: "form-role", placeholder: "Role (optional)", value: draft.value.role, onInput: field("role") }),
                h("button", { id: "form-submit", type: "submit" }, "Add contact"),
              ),
              h("p", { id: "form-error", class: "error", role: "alert" }, formError.value),
            ),
          ),
        ),
      );
  },
});

const app = createApp(App);
app.mount(document.getElementById("root") as HTMLElement);
