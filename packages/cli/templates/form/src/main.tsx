import { render } from "rendrix/jsx-runtime";

const name = (<input id="name" type="text" />) as HTMLInputElement;
const email = (<input id="email" type="email" />) as HTMLInputElement;
const plan = (
  <select id="plan">
    <option value="free">Free</option>
    <option value="pro">Pro</option>
  </select>
) as HTMLSelectElement;
const seats = (<input id="seats" type="range" min="1" max="20" step="1" value="3" />) as HTMLInputElement;
const seatCount = (<span>3</span>) as HTMLSpanElement;
const terms = (<input id="terms" type="checkbox" />) as HTMLInputElement;
const result = (<p id="result" role="status"></p>) as HTMLParagraphElement;

seats.addEventListener("input", () => {
  seatCount.textContent = String(seats.valueAsNumber);
});

function problem(): string | null {
  if (!name.value.trim()) return "Enter your name.";
  if (!/^[^@\s]+@[^@\s]+$/.test(email.value)) return "Enter a valid email address.";
  if (!terms.checked) return "Accept the terms to continue.";
  return null;
}

function submit(event: Event): void {
  event.preventDefault();
  const error = problem();
  result.className = error ? "error" : "";
  result.textContent = error ?? `Thanks, ${name.value.trim()}: ${plan.value} plan, ${seats.value} seats.`;
}

render(
  <form onSubmit={submit} novalidate>
    <h1>Sign up</h1>
    <label>Name {name}</label>
    <label>Email {email}</label>
    <label>Plan {plan}</label>
    <label>
      <span>Seats: {seatCount}</span>
      {seats}
    </label>
    <label class="check">{terms} I accept the terms</label>
    <button type="submit">Create account</button>
    {result}
  </form>,
  document.getElementById("root")!,
);
