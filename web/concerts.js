// Live Radar and watchlists — manually curated (LAR-24 criteria: real live
// performance — bands, choirs, orchestras, jazz, African music — over DJ
// nights). The big touring concerts come automatically from whatsonincapetown;
// this is the supplement. Updated via Linear + 'ask Claude'.
// Last refresh: 2026-12-14 — Kirstenbosch, CPO (Webtickets), Maynardville 2027,
// Symphony Choir, CTIJF 2027 and Klopse carnival listings.
const LIVE_RADAR = [
  // December
  { start: '2026-12-16', title: 'A Galaxy of Sound – The Music of John Williams', venue: 'Cape Town City Hall', pri: 'High', note: 'Cape Town Philharmonic plays John Williams film scores · 19:30' },
  { start: '2026-12-16', title: 'Klopse carnival opens – Voorsmaakie', venue: 'Athlone Stadium', pri: 'Medium', note: 'First minstrel competition day · banjo, ghoema, brass troupes · permits were pending, confirm' },
  { start: '2026-12-18', title: 'Symphony Choir – The Christmas Story', venue: 'Cape Town City Hall', pri: 'High', note: 'Choir + guest soprano: Rutter and Christmas choral works · Fri 19:00, also Sat 19th 15:00' },
  { start: '2026-12-27', title: 'Lira', venue: 'Kirstenbosch', pri: 'High', note: 'SA soul/Afro-pop with live band · Sunday sunset concert 17:15' },
  { start: '2026-12-31', title: 'NYE: Matthew Mole + Congo Cowboys', venue: 'Kirstenbosch', pri: 'High', note: 'New Year\'s Eve in the gardens · 20:30–midnight' },

  // January
  { start: '2027-01-02', title: 'Tweede Nuwe Jaar – Kaapse Klopse parade', venue: 'Somerset Road, Green Point', pri: 'MUST', note: 'Cape Town\'s minstrel street parade through Green Point · permits were pending, confirm date' },
  { start: '2027-01-02', title: 'WAV. Festival', venue: 'Green Point Track', pri: 'High', note: 'Ty Dolla $ign, Mafikizolo, KWN + more · same day as the Klopse parade' },
  { start: '2027-01-03', title: 'Simphiwe Dana + Selaelo Selota', venue: 'Kirstenbosch', pri: 'MUST', note: 'Afro-soul/jazz voice + jazz guitarist · 17:15' },
  { start: '2027-01-14', title: 'CPO Resonance Summer Festival – FOM Gala', venue: 'Cape Town City Hall', pri: 'Medium', note: 'Opens the orchestra\'s summer festival · 19:30' },
  { start: '2027-01-17', title: 'CPO Resonance – Ode to Joy', venue: 'Cape Town City Hall', pri: 'High', note: 'Summer festival, Sunday 16:00' },
  { start: '2027-01-19', title: 'Jazz in the Park', venue: 'Maynardville, Wynberg', pri: 'High', note: 'Open-air jazz evening in the park' },
  { start: '2027-01-21', title: 'CPO Resonance – Baroque Brilliance', venue: 'Cape Town City Hall', pri: 'Medium', note: 'Summer festival · 19:30' },
  { start: '2027-01-22', title: 'Cape Town Philharmonic at Maynardville', venue: 'Maynardville, Wynberg', pri: 'High', note: 'Open-air orchestra, 22–23 Jan · programme TBA' },
  { start: '2027-01-24', title: 'Just Jinjer + GoodLuck', venue: 'Kirstenbosch', pri: 'Medium', note: 'SA rock + live electronic band · 17:15' },
  { start: '2027-01-28', title: 'CPO Resonance – Opera Gala', venue: 'Cape Town City Hall', pri: 'Medium', note: 'Summer festival · 19:30' },
  { start: '2027-01-31', title: 'Broadway at Kirstenbosch – Jessica Vosk + CPO', venue: 'Kirstenbosch', pri: 'Medium', note: 'Broadway star with full orchestra · 17:30' },

  // February
  { start: '2027-02-14', title: 'Sunset Serenades', venue: 'Maynardville, Wynberg', pri: 'Medium', note: 'Open-air music evening · also 21 Feb' },
  { start: '2027-02-21', title: 'Mango Groove', venue: 'Kirstenbosch', pri: 'MUST', note: 'SA legends, kwela/marabi pop with a big live band · 17:15' },
  { start: '2027-02-28', title: 'The Parlotones', venue: 'Kirstenbosch', pri: 'Medium', note: 'SA rock · 17:15' },

  // March — Cape Town International Jazz Festival month (4–26 Mar)
  { start: '2027-03-07', title: 'Rachmaninoff\'s Third – CPO + Emanuil Ivanov', venue: 'Kirstenbosch', pri: 'High', note: 'Piano concerto outdoors, with the CT International Piano Competition · 17:15' },
  { start: '2027-03-07', title: 'Cape Town Opera – Vienna in the Park', venue: 'Maynardville, Wynberg', pri: 'Medium', note: 'Open-air opera/operetta · also 14 Mar' },
  { start: '2027-03-12', title: 'CTIJF Homecoming weekend', venue: 'City venues', pri: 'MUST', note: '12–13 Mar · first flagship weekend of the jazz-festival month' },
  { start: '2027-03-14', title: 'CTIJF free community concert', venue: 'Guga S\'thebe, Langa', pri: 'High', note: 'Free · part of the jazz-festival month' },
  { start: '2027-03-14', title: 'Goldfish', venue: 'Kirstenbosch', pri: 'Medium', note: 'Live electronic duo (sax, bass, decks) · 17:30' },
  { start: '2027-03-17', title: 'CTIJF free community concert', venue: 'Greenmarket Square', pri: 'High', note: 'Free, in the city centre' },
  { start: '2027-03-19', title: 'Cape Town International Jazz Festival – main weekend', venue: 'Company\'s Garden, Greenmarket Sq, St George\'s Cathedral', pri: 'MUST', note: '19–21 Mar · first acts: Simphiwe Dana, Mahotella Queens, The Joy, Ballaké Sissoko, Mohini Dey · tickets on Quicket' },
  { start: '2027-03-21', title: 'Jeremy Loops', venue: 'Kirstenbosch', pri: 'Medium', note: 'Live-looping folk-pop · clashes with CTIJF Sunday' },
];

const CONCERT_NOTES = `
<h4>🎷 Cape Town Int. Jazz Festival — March 2027</h4>
<p><strong>MUST.</strong> Now a month across the city (4–26 Mar): Homecoming
weekend 12–13 Mar, main weekend 19–21 Mar in the Company's Garden,
Greenmarket Square and St George's Cathedral (no longer at the CTICC), plus
free community concerts. 22 South African + 16 international acts; more
names still to come. Buy early if big names land — Quicket.</p>
<h4>🇿🇦 Joburg — weekend-trip candidates</h4>
<p>9 Jan: Tyla @ Expo Centre Nasrec (Cape Town show 4 Jan) ·
6 Feb: KALEO @ Marks Park (Cape Town 4 Feb) ·
31 Jan: Milk + Cookies Joburg, reportedly with Olivia Dean (unconfirmed)</p>
<h4>📅 Summer seasons to keep an eye on</h4>
<p>Kirstenbosch Sunday concerts run to 28 Mar (Chef'Special + Neon Dreams
close it) · Maynardville open-air season 13 Jan–14 Mar · Oude Libertas
amphitheatre (Stellenbosch) — 2026/27 programme not published yet ·
fabric Cape Town 16 Jan at the Castle of Good Hope (DJs, not live) ·
Calabash and ULTRA SA — no 2027 dates found yet.</p>
<h4>👀 Watchlist</h4>
<p>Lizwi Choir (Khayelitsha; lizwichoir.com) and Major Voices (isicathamiya
male choir) — no dates announced; Major Voices have busked at the V&A
Waterfront. Klopse/Cape Malay choir season: carnival competitions at
Athlone Stadium 9 and 16 Jan after the 2 Jan parade.</p>`;
