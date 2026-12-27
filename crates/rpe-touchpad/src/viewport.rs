//! The Direct Manipulation viewport that turns contacts into motion.
//!
//! It draws nothing. The app asks it for motion once per frame, which Direct
//! Manipulation calls a manual update.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use windows::{
    core::{implement, Ref, Result},
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::DirectManipulation::*,
        System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
    },
};

use crate::gesture::{Event, Gesture, Sheet, Status};

/// Free of the window's size: only the viewport's motion is used, never what
/// part of the window it covers.
const SIDE: i32 = 1000;

/// `RAILS_X` and `RAILS_Y` would bring the axis lock back.
const GESTURES: DIRECTMANIPULATION_CONFIGURATION = DIRECTMANIPULATION_CONFIGURATION(
    DIRECTMANIPULATION_CONFIGURATION_INTERACTION.0
        | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_X.0
        | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_Y.0
        | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_INERTIA.0
        | DIRECTMANIPULATION_CONFIGURATION_SCALING.0,
);

#[derive(Default)]
struct State {
    gesture: Gesture,
    /// Fingers are down, even if they have not moved yet.
    touched: bool,
}

/// Shared with the handler. Never lock it across a call into Direct
/// Manipulation, which calls the handler back.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<State>>);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) struct Viewport {
    window: HWND,
    manager: IDirectManipulationManager,
    updates: IDirectManipulationUpdateManager,
    viewport: IDirectManipulationViewport,
    shared: Shared,
}

impl Viewport {
    /// COM must be initialized on this thread, which must own `window`.
    pub fn new(window: HWND) -> Result<Self> {
        // SAFETY: the class and the interface belong together, and COM is
        // initialized. The call fails cleanly where the class is missing.
        let manager: IDirectManipulationManager =
            unsafe { CoCreateInstance(&DirectManipulationManager, None, CLSCTX_INPROC_SERVER)? };
        // SAFETY: `manager` is alive, and `window` belongs to this thread. A
        // null frame provider is allowed with manual updates.
        let (updates, viewport) = unsafe {
            (
                manager.GetUpdateManager()?,
                manager.CreateViewport::<_, IDirectManipulationViewport>(None, window)?,
            )
        };
        // Dropping it from here on cleans up whatever was set up.
        let this = Self {
            window,
            manager,
            updates,
            viewport,
            shared: Shared::default(),
        };
        let handler: IDirectManipulationViewportEventHandler = Handler(this.shared.clone()).into();
        let area = RECT {
            left: 0,
            top: 0,
            right: SIDE,
            bottom: SIDE,
        };
        // SAFETY: every object is alive, `area` outlives its call, and the
        // viewport holds its own reference to the handler.
        unsafe {
            this.viewport.ActivateConfiguration(GESTURES)?;
            this.viewport
                .SetViewportOptions(DIRECTMANIPULATION_VIEWPORT_OPTIONS_MANUALUPDATE)?;
            this.viewport.SetViewportRect(&area)?;
            this.viewport.AddEventHandler(Some(window), &handler)?;
            this.manager.Activate(window)?;
            this.viewport.Enable()?;
            this.updates.Update(None)?;
        }
        Ok(this)
    }

    /// Take a contact over from the wheel messages it would become.
    pub fn take(&self, pointer: u32) -> Result<()> {
        // SAFETY: `viewport` is alive. An unknown pointer is an error.
        unsafe { self.viewport.SetContact(pointer)? };
        let mut state = self.shared.lock();
        state.gesture.contact();
        state.touched = true;
        Ok(())
    }

    /// Whether there may be motion to collect.
    pub fn is_live(&self) -> bool {
        let state = self.shared.lock();
        state.touched || state.gesture.is_live()
    }

    /// Everything that happened since the last call.
    pub fn update(&self) -> Result<Vec<Event>> {
        // SAFETY: `updates` is alive, and its frame provider may be null.
        unsafe { self.updates.Update(None)? };
        Ok(self.shared.lock().gesture.take_events())
    }

    /// End the gesture and let go of its fingers.
    pub fn cancel(&self) -> Result<()> {
        {
            let mut state = self.shared.lock();
            state.gesture.cancel();
            state.touched = false;
        }
        // SAFETY: `viewport` is alive; both calls are allowed at any time.
        unsafe {
            self.viewport.ReleaseAllContacts()?;
            self.viewport.Stop()
        }
    }
}

impl Drop for Viewport {
    fn drop(&mut self) {
        // SAFETY: the objects are alive until the fields drop. `Abandon`
        // also releases the handler. Nothing can be done about a failure,
        // such as the window being gone already.
        unsafe {
            let _ = self.viewport.Stop();
            let _ = self.viewport.Abandon();
            let _ = self.manager.Deactivate(self.window);
        }
    }
}

#[implement(
    IDirectManipulationViewportEventHandler,
    IDirectManipulationInteractionEventHandler
)]
struct Handler(Shared);

impl IDirectManipulationViewportEventHandler_Impl for Handler_Impl {
    fn OnViewportStatusChanged(
        &self,
        viewport: Ref<IDirectManipulationViewport>,
        current: DIRECTMANIPULATION_STATUS,
        _previous: DIRECTMANIPULATION_STATUS,
    ) -> Result<()> {
        let status = match current {
            DIRECTMANIPULATION_RUNNING => Status::Fingers,
            DIRECTMANIPULATION_INERTIA => Status::Momentum,
            _ => Status::Nothing,
        };
        let go_home = self.0.lock().gesture.status(status);
        if go_home && current == DIRECTMANIPULATION_READY {
            let side = SIDE as f32;
            // SAFETY: Direct Manipulation keeps the viewport alive while it
            // calls this, and allows the call from here.
            unsafe { viewport.ok()?.ZoomToRect(0.0, 0.0, side, side, false)? };
        }
        Ok(())
    }

    fn OnViewportUpdated(&self, _viewport: Ref<IDirectManipulationViewport>) -> Result<()> {
        Ok(())
    }

    fn OnContentUpdated(
        &self,
        _viewport: Ref<IDirectManipulationViewport>,
        content: Ref<IDirectManipulationContent>,
    ) -> Result<()> {
        let mut matrix = [0.0; 6];
        // SAFETY: Direct Manipulation keeps the content alive while it calls
        // this, and the binding passes the matrix's length along.
        unsafe { content.ok()?.GetContentTransform(&mut matrix)? };
        self.0.lock().gesture.moved(Sheet {
            scale: matrix[0],
            offset: [matrix[4], matrix[5]],
        });
        Ok(())
    }
}

impl IDirectManipulationInteractionEventHandler_Impl for Handler_Impl {
    fn OnInteraction(
        &self,
        _viewport: Ref<IDirectManipulationViewport2>,
        interaction: DIRECTMANIPULATION_INTERACTION_TYPE,
    ) -> Result<()> {
        match interaction {
            DIRECTMANIPULATION_INTERACTION_BEGIN => self.0.lock().touched = true,
            DIRECTMANIPULATION_INTERACTION_END => self.0.lock().touched = false,
            _ => {}
        }
        Ok(())
    }
}
