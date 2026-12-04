// SPDX-License-Identifier: AGPL-3.0-or-later
// The page is built from elements and text nodes only. Nothing here or in
// what uses it parses a string as markup: a file's name is data from a
// backup and is shown as text whatever it holds.

export type Child = Node | string | null | false;
type Attributes = Record<string, string | boolean>;

export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  attributes: Attributes = {},
  ...children: Child[]
): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) {
    if (value === false) continue;
    element.setAttribute(name, value === true ? "" : value);
  }
  add(element, ...children);
  return element;
}

export function add(parent: Node, ...children: Child[]): void {
  for (const child of children) {
    if (child === null || child === false) continue;
    parent.appendChild(typeof child === "string" ? document.createTextNode(child) : child);
  }
}

export function clear(parent: Node): void {
  while (parent.firstChild !== null) parent.removeChild(parent.firstChild);
}

export function button(text: string, onClick: () => void, attributes: Attributes = {}): HTMLButtonElement {
  const made = el("button", { type: "button", ...attributes }, text);
  made.addEventListener("click", onClick);
  return made;
}

export function field(text: string, control: HTMLElement, hint?: string): HTMLLabelElement {
  return el("label", { class: "field" }, el("span", {}, text), control, hint === undefined ? null : el("small", {}, hint));
}

export function need<T extends HTMLElement = HTMLElement>(id: string): T {
  const element = document.getElementById(id);
  if (element === null) throw new Error(`#${id} is missing`);
  return element as T;
}
