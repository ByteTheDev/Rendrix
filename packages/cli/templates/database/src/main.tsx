import { render } from "rendrix/jsx-runtime";
import { db } from "rendrix";

const status = (<pre>Opening SQLite database...</pre>) as HTMLPreElement;

render(
  <main>
    <h1>Rendrix SQLite Database App</h1>
    {status}
  </main>,
  document.getElementById("root")!,
);

(async () => {
  const conn = await db.open(":memory:");
  await conn.migrate([
    { version: 1, name: "create_notes", sql: "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);" },
  ]);
  await conn.run("INSERT INTO notes (body) VALUES (?1)", ["Hello from native async SQLite!"]);
  const rows = await conn.all("SELECT id, body FROM notes ORDER BY id");
  status.textContent = JSON.stringify(rows, null, 2);
})();
