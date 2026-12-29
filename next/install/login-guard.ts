// The original dialog offers Check again for a Machine browser that cannot
// become available here. Guard that action only in a live challenge with
// copy text. No link, code or account passes through the shell guard.
export function guardLoginBrowser(): void {
  const style = document.createElement("style");
  style.textContent = `
    [data-subscription-authorization]:has(> code) > [data-link-browser-unavailable],
    [data-subscription-authorization]:has(> code) > .MuiTypography-caption { display: none }
    [data-subscription-authorization] > code {
      white-space: pre-wrap; overflow-wrap: anywhere; user-select: text; -webkit-user-select: text;
    }
    [data-subscription-authorization] > code::before {
      content: "Copy the address and open it in this Machine’s browser in the old Matrix.";
      display: block; margin-bottom: .5em;
    }`;
  document.head.append(style);
}
