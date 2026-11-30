// A stand-in for a script vite builds into web/dist/assets/, named by its contents.
// It is only served by the server.rs tests; it is long enough (over 1 KiB) to be gzipped.
const rows = [
  { name: "Fire Dispatch", tg: 101, kind: "talkgroup", note: "the county's fire dispatch channel" },
  { name: "Fire Tac 1", tg: 102, kind: "talkgroup", note: "a tactical channel for fire ground traffic" },
  { name: "Fire Tac 2", tg: 103, kind: "talkgroup", note: "a second tactical channel for fire ground traffic" },
  { name: "EMS Dispatch", tg: 201, kind: "talkgroup", note: "the county's ambulance dispatch channel" },
  { name: "EMS Hospital", tg: 202, kind: "talkgroup", note: "ambulances talking to the hospitals" },
  { name: "Police Dispatch", tg: 301, kind: "talkgroup", note: "the city's police dispatch channel" },
  { name: "Police Tac 1", tg: 302, kind: "talkgroup", note: "a tactical channel for police operations" },
  { name: "Police Tac 2", tg: 303, kind: "talkgroup", note: "a second tactical channel for police operations" },
  { name: "Public Works", tg: 401, kind: "talkgroup", note: "roads, water and the city's other public works" },
  { name: "Schools", tg: 501, kind: "talkgroup", note: "the school district's buses and buildings" },
];

export function render(root) {
  for (const row of rows) {
    const li = document.createElement("li");
    li.textContent = `${row.name} (${row.kind} ${row.tg}): ${row.note}`;
    root.appendChild(li);
  }
}
