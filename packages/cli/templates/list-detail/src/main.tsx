import { render } from "rendrix/jsx-runtime";

interface Item {
  title: string;
  body: string;
}

const items: Item[] = [
  { title: "Getting started", body: "Edit src/main.tsx and save: `rendrix dev` rebuilds the app." },
  { title: "Layout", body: "The two panes are a CSS grid. The list and the detail view scroll on their own." },
  { title: "Keyboard", body: "Press the up and down arrow keys to move through the list." },
];

let selected = 0;
const title = (<h1></h1>) as HTMLHeadingElement;
const body = (<p></p>) as HTMLParagraphElement;
const buttons = items.map((item, index) => (<button onClick={() => select(index)}>{item.title}</button>) as HTMLButtonElement);

function select(index: number): void {
  selected = Math.max(0, Math.min(items.length - 1, index));
  buttons.forEach((button, i) => button.setAttribute("aria-current", String(i === selected)));
  title.textContent = items[selected]!.title;
  body.textContent = items[selected]!.body;
}

document.addEventListener("keydown", (event) => {
  if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
  event.preventDefault();
  select(selected + (event.key === "ArrowDown" ? 1 : -1));
  buttons[selected]!.focus();
});

render(
  <main class="layout">
    <ul aria-label="Items">
      {buttons.map((button) => (<li>{button}</li>))}
    </ul>
    <article aria-live="polite">
      {title}
      {body}
    </article>
  </main>,
  document.getElementById("root")!,
);
select(0);
