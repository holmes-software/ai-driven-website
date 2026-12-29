use anyhow::{anyhow, Result};
use rocket::http::{ContentType, Header, Status};
use rocket::request::Request;
use rocket::response::{self, Responder, Response};
use rocket::{get, State};
use std::io::Cursor;

use crate::AppState;

const TEMPLATE: &str = include_str!("../templates/resume.typ");

pub struct PdfResponse(pub Vec<u8>);

impl<'r> Responder<'r, 'static> for PdfResponse {
    fn respond_to(self, _req: &'r Request<'_>) -> response::Result<'static> {
        let len = self.0.len();
        Response::build()
            .header(ContentType::PDF)
            .header(Header::new(
                "Content-Disposition",
                "attachment; filename=\"joshua-holmes-resume.pdf\"",
            ))
            .sized_body(len, Cursor::new(self.0))
            .ok()
    }
}

#[get("/resume.pdf")]
pub async fn get_resume(state: &State<AppState>) -> Result<PdfResponse, Status> {
    let profile_bytes = tokio::fs::read(&state.profile_path).await.map_err(|e| {
        eprintln!("[resume] cannot read profile: {e}");
        Status::InternalServerError
    })?;
    let profile_json = String::from_utf8(profile_bytes).map_err(|e| {
        eprintln!("[resume] profile not utf-8: {e}");
        Status::InternalServerError
    })?;

    let pdf_bytes = tokio::task::spawn_blocking(move || render_pdf(&profile_json))
        .await
        .map_err(|e| {
            eprintln!("[resume] join error: {e}");
            Status::InternalServerError
        })?
        .map_err(|e| {
            eprintln!("[resume] render error: {e:#}");
            Status::InternalServerError
        })?;

    Ok(PdfResponse(pdf_bytes))
}

fn render_pdf(profile_json: &str) -> Result<Vec<u8>> {
    let doc = compile(profile_json)?;
    let pdf = typst_pdf::pdf(&doc, &typst_pdf::PdfOptions::default())
        .map_err(|errs| anyhow!("typst pdf export errors: {errs:?}"))?;
    Ok(pdf)
}

/// Lays out the resume template with this profile.
fn compile(profile_json: &str) -> Result<typst::layout::PagedDocument> {
    use typst::foundations::{Dict, IntoValue, Str};
    use typst_as_lib::TypstEngine;

    let engine = TypstEngine::builder()
        .main_file(TEMPLATE)
        .search_fonts_with(typst_as_lib::typst_kit_options::TypstKitFontOptions::default())
        .build();

    let mut inputs = Dict::new();
    inputs.insert(Str::from("profile"), profile_json.into_value());

    engine
        .compile_with_input(inputs)
        .output
        .map_err(|errs| anyhow!("typst compile errors: {errs:?}"))
}

#[cfg(test)]
mod tests {
    use super::{compile, render_pdf};
    use typst::layout::{Frame, FrameItem};

    fn real_profile() -> serde_json::Value {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/data/profile.json");
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    /// The resume's text, one line per laid-out run of text.
    fn text_of(profile: &serde_json::Value) -> String {
        fn walk(frame: &Frame, out: &mut String) {
            for (_, item) in frame.items() {
                match item {
                    FrameItem::Group(group) => walk(&group.frame, out),
                    FrameItem::Text(text) => {
                        out.push_str(text.text.as_str());
                        out.push('\n');
                    }
                    _ => {}
                }
            }
        }
        let doc = compile(&profile.to_string()).expect("compiles");
        let mut out = String::new();
        for page in &doc.pages {
            walk(&page.frame, &mut out);
        }
        out
    }

    #[test]
    fn renders_the_real_profile_as_a_pdf() {
        let pdf = render_pdf(&real_profile().to_string()).expect("renders");
        assert!(pdf.starts_with(b"%PDF"));
    }

    #[test]
    fn education_appears_only_when_present() {
        let mut profile = real_profile();
        profile.as_object_mut().unwrap().remove("education");
        let text = text_of(&profile);
        assert!(text.contains("Experience"));
        assert!(!text.contains("Education"));
        profile["education"] = serde_json::json!([]);
        assert!(!text_of(&profile).contains("Education"));
    }

    #[test]
    fn projects_appear_only_when_present() {
        let mut profile = real_profile();
        profile["projects"] = serde_json::json!([]);
        let text = text_of(&profile);
        assert!(text.contains("Experience"));
        assert!(!text.contains("Projects"));
        profile["projects"] = serde_json::json!([{
            "title": "Sample", "description": "A sample project.",
            "image": "/api/images/projects/x.png", "link": "https://example.com"
        }]);
        assert!(text_of(&profile).contains("Projects"));
    }

    #[test]
    fn renders_every_kind_of_education_entry() {
        let mut profile = real_profile();
        profile["education"] = serde_json::json!([
            {"institution": "Full Example University", "degree": "BS", "field": "Computer Science",
             "status": "completed", "start": "Aug 2015", "end": "May 2019"},
            {"institution": "Degree Only College", "degree": "Certificate", "field": null,
             "status": "attended", "start": null, "end": "Feb 2022"},
            {"institution": "Still Going Institute", "degree": null, "field": null,
             "status": "in_progress", "start": "Jan 2025", "end": null},
            {"institution": "No Dates School", "degree": null, "field": null,
             "status": "completed", "start": null, "end": null}
        ]);
        let text = text_of(&profile);
        for expected in [
            "Education",
            "Full Example University",
            "BS, Computer Science",
            "Aug 2015",
            "May 2019",
            "Degree Only College",
            "Certificate",
            "(attended)",
            "Still Going Institute",
            "(in progress)",
            "Present",
            "No Dates School",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
        }
        // Template code must never leak into the document as text.
        for leaked in ["filter", "join", "=>", "#let", "none"] {
            assert!(
                !text.contains(leaked),
                "template code {leaked:?} leaked into:\n{text}"
            );
        }
    }
}
