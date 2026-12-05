//! An element that scrolls its child with the editor, so each result stays
//! level with its line.
//!
//! The editor's scroll handle is private to gpui-base, but its offset, the
//! bounds of its text area and the rows it laid out are public. The child is
//! built for those rows while this element prepaints, laid out with line 0 at
//! its top and shifted to where the editor drew line 0 this frame. The element
//! must come after the editor in the tree: the editor settles its scroll
//! offset (following the cursor, clamping) in its own prepaint, so reading it
//! here, rather than in `render`, keeps the two columns in step on the same
//! frame.

use std::ops::Range;
use std::panic::Location;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, Element, ElementId, Entity,
    GlobalElementId, InspectorElementId, LayoutId, Pixels, Style, Window, point, px, relative,
    size,
};
use gpui_component::input::EditorState;

/// What builds the child for the rows the editor has in view.
type Build = Box<dyn FnOnce(Range<usize>, &mut App) -> AnyElement>;

/// Draws what is built for the editor's rows in view, clipped to this
/// element's box and moved by the editor's vertical scroll.
pub(crate) struct FollowEditorScroll {
    editor: Entity<EditorState>,
    build: Option<Build>,
}

impl FollowEditorScroll {
    /// Follows `editor`, drawing what `build` returns for the rows it laid
    /// out.
    pub(crate) fn new(
        editor: Entity<EditorState>,
        build: impl FnOnce(Range<usize>, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            editor,
            build: Some(Box::new(build)),
        }
    }

    /// How far down from the top of this element, at `bounds`, the editor's
    /// line 0 sits now, read from the editor in `cx`.
    ///
    /// # Remarks
    ///
    /// Before the editor's first paint its text area is unknown; line 0
    /// then sits at the top, moved only by the scroll offset.
    fn shift(&self, bounds: Bounds<Pixels>, cx: &App) -> Pixels {
        let editor = self.editor.read(cx);
        let text_top = editor.input_bounds().origin.y;
        if text_top == px(0.) {
            return editor.scroll_offset().y;
        }
        text_top + editor.scroll_offset().y - bounds.origin.y
    }
}

impl Element for FollowEditorScroll {
    type RequestLayoutState = ();
    type PrepaintState = Option<AnyElement>;

    /// No id: the element keeps no state between frames.
    fn id(&self) -> Option<ElementId> {
        None
    }

    /// No source location is reported to the inspector.
    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    /// Lays out a box filling the parent; the child waits for the editor.
    /// Takes the window and app; the ids are unused. Returns the box's layout
    /// id.
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    /// Builds the child for the rows the editor has in view, then lays it out
    /// as wide as `bounds`, shifted by the editor's current scroll and
    /// clipped to them. Returns the child, to paint. The ids and layout state
    /// are unused.
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let build = self.build.take()?;
        let rows = self.editor.read(cx).visible_row_range().unwrap_or_default();
        let origin = bounds.origin + point(px(0.), self.shift(bounds, cx));
        let mut child = build(rows, cx);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let space = size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::MinContent,
            );
            child.layout_as_root(space, window, cx);
            child.prepaint_at(origin, window, cx);
        });
        Some(child)
    }

    /// Paints the child clipped to `bounds`. The ids and layout state are
    /// unused.
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        child: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = child {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                child.paint(window, cx);
            });
        }
    }
}
