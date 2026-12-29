import { escapeHtml } from "./util";
import { syncTheme, wireThemeControls } from "./theme";
import { trackView } from "./track";

interface Experience {
  title: string;
  company: string;
  start: string;
  end: string | null;
  achievements: string[];
}

interface Project {
  title: string;
  description: string;
  image: string;
  link: string;
}

interface Book {
  title: string;
  author: string;
  image: string;
}

interface Profile {
  about: { description: string; profile_pic: string };
  experience: Experience[];
  projects: Project[];
  books?: Book[];
}

const $ = <T extends Element = Element>(sel: string) =>
  document.querySelector(sel) as T | null;

async function fetchProfile(): Promise<Profile> {
  const res = await fetch("/api/profile");
  if (!res.ok) throw new Error(`profile fetch failed: ${res.status}`);
  return res.json();
}

function renderProfile(profile: Profile) {
  const pic = $<HTMLImageElement>(".about .profile-pic");
  if (pic) pic.src = profile.about.profile_pic;
  const desc = $(".about .description");
  if (desc) desc.textContent = profile.about.description;

  const expList = $(".experience-list");
  if (expList) {
    expList.innerHTML = profile.experience
      .map(
        (e) => `
          <li class="experience-item">
            <div class="experience-body">
              <div class="experience-header">
                <div class="experience-heading">
                  <h3 class="experience-role">${escapeHtml(e.title)}</h3>
                  <p class="experience-company">${escapeHtml(e.company)}</p>
                </div>
                <p class="experience-dates" aria-label="${escapeHtml(e.start)} to ${
                  e.end ? escapeHtml(e.end) : "Present"
                }">
                  <time>${escapeHtml(e.start)}</time>
                  <span aria-hidden="true">to</span>
                  <time>${e.end ? escapeHtml(e.end) : "Present"}</time>
                </p>
              </div>
              <ul class="experience-achievements">
                ${e.achievements.map((a) => `<li>${escapeHtml(a)}</li>`).join("")}
              </ul>
            </div>
          </li>`,
      )
      .join("");
  }

  // With no projects, drop the whole section rather than show an empty heading.
  if (profile.projects.length === 0) {
    $("#projects")?.remove();
  }
  const grid = $(".projects-grid");
  if (grid) {
    grid.innerHTML = profile.projects
      .map(
        (p) => `
          <a class="project-card" href="${encodeURI(p.link)}" target="_blank" rel="noopener">
            <img src="${encodeURI(p.image)}" alt="${escapeHtml(p.title)}" />
            <div class="project-body">
              <h3 class="project-title">${escapeHtml(p.title)}</h3>
              <p class="project-description">${escapeHtml(p.description)}</p>
            </div>
          </a>`,
      )
      .join("");
  }

  // Favorite books: covers are plain images, not links. No books, no section.
  const books = profile.books ?? [];
  if (books.length === 0) {
    $("#books")?.remove();
  }
  const shelf = $(".books-grid");
  if (shelf) {
    shelf.innerHTML = books
      .map(
        (b) => `
          <li class="book-card">
            <img class="book-cover" src="${encodeURI(b.image)}" alt="Cover of ${escapeHtml(b.title)}" />
            <h3 class="book-title">${escapeHtml(b.title)}</h3>
            <p class="book-author">${escapeHtml(b.author)}</p>
          </li>`,
      )
      .join("");
  }
}

function wireControls() {
  wireThemeControls();
  syncTheme();
  $<HTMLButtonElement>("#download-resume")?.addEventListener("click", () => {
    window.location.href = "/api/resume.pdf";
  });
}

async function main() {
  wireControls();
  const profile = await fetchProfile();
  renderProfile(profile);
  trackView("home");
}

main().catch((e) => {
  console.error(e);
  document.body.insertAdjacentHTML(
    "afterbegin",
    `<pre style="color:red;padding:1rem">Failed to load: ${escapeHtml(
      String(e),
    )}</pre>`,
  );
});
