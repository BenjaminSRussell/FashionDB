//! Small BeautifulSoup-like helpers on top of `scraper` (decompose, select_one, stripped_strings).
//!
//! Differences to BeautifulSoup + `html.parser` exist only for malformed markup (html5ever applies the HTML5
//! tree-construction rules); the parity fixtures use well-formed documents.

use ego_tree::NodeId;
use scraper::{ElementRef, Html, Selector};

pub struct Doc {
    pub html: Html,
}

fn sel(css: &str) -> Selector {
    Selector::parse(css).unwrap_or_else(|e| panic!("bad selector {css}: {e:?}"))
}

impl Doc {
    pub fn parse(src: &str) -> Doc {
        Doc {
            html: Html::parse_document(src),
        }
    }

    pub fn el(&self, id: NodeId) -> ElementRef<'_> {
        ElementRef::wrap(self.html.tree.get(id).expect("node")).expect("element")
    }

    /// `soup(tags)` + `decompose()` for every match (whole document).
    pub fn decompose_all(&mut self, css: &str) {
        let ids: Vec<NodeId> = self.html.select(&sel(css)).map(|e| e.id()).collect();
        self.detach(ids);
    }

    /// Decompose every descendant of `root` (or of the whole document when `None`) matching `css`.
    pub fn decompose_within(&mut self, root: Option<NodeId>, css: &str) {
        let s = sel(css);
        let ids: Vec<NodeId> = match root {
            Some(r) => self.el(r).select(&s).map(|e| e.id()).collect(),
            None => self.html.select(&s).map(|e| e.id()).collect(),
        };
        self.detach(ids);
    }

    fn detach(&mut self, ids: Vec<NodeId>) {
        for id in ids {
            if let Some(mut n) = self.html.tree.get_mut(id) {
                n.detach();
            }
        }
    }

    /// First selector (in order) that matches anything; returns its first match in document order.
    pub fn first_of(&self, selectors: &[&str]) -> Option<NodeId> {
        selectors
            .iter()
            .find_map(|c| self.html.select(&sel(c)).next().map(|e| e.id()))
    }

    pub fn select_ids(&self, root: Option<NodeId>, css: &str) -> Vec<NodeId> {
        let s = sel(css);
        match root {
            Some(r) => self.el(r).select(&s).map(|e| e.id()).collect(),
            None => self.html.select(&s).map(|e| e.id()).collect(),
        }
    }

    pub fn body_or_root(&self) -> Option<NodeId> {
        self.html.select(&sel("body")).next().map(|e| e.id())
    }

    /// `' '.join(el.stripped_strings)`
    pub fn joined_text(&self, id: NodeId) -> String {
        self.el(id)
            .text()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn attr(&self, id: NodeId, name: &str) -> Option<String> {
        self.el(id).value().attr(name).map(str::to_string)
    }
}
