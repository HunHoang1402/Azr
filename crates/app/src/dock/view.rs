use windows::Foundation::TimeSpan;
use windows::UI::Color;
use windows::UI::Composition::{
    CompositionClip, CompositionDrawingSurface, CompositionStretch, Compositor, ContainerVisual,
    SpringScalarNaturalMotionAnimation, SpriteVisual,
};
use windows_core::{Interface, Result, HSTRING};
use windows_numerics::{Vector2, Vector3};

fn ms(v: u32) -> TimeSpan {
    TimeSpan {
        Duration: v as i64 * 10_000,
    }
}

pub fn spring(
    comp: &Compositor,
    ratio: f32,
    period_ms: u32,
) -> Result<SpringScalarNaturalMotionAnimation> {
    let a = comp.CreateSpringScalarAnimation()?;
    a.SetDampingRatio(ratio)?;
    a.SetPeriod(ms(period_ms))?;
    Ok(a)
}

fn f32_ref(v: f32) -> Result<windows::Foundation::IReference<f32>> {
    windows::Foundation::PropertyValue::CreateSingle(v)?.cast()
}

pub fn rounded_clip(comp: &Compositor, w: f32, h: f32, r: f32) -> Result<CompositionClip> {
    let g = comp.CreateRoundedRectangleGeometry()?;
    g.SetSize(Vector2 { X: w, Y: h })?;
    g.SetCornerRadius(Vector2 { X: r, Y: r })?;
    let c = comp.CreateGeometricClip()?;
    c.SetGeometry(&g)?;
    c.cast()
}

pub enum Kind {
    Start,
    App { path: String },
    Separator,
}

pub struct View {
    pub kind: Kind,
    pub node: ContainerVisual,
    pub icon: Option<SpriteVisual>,
    pub dot: Option<SpriteVisual>,
    base_w: f32,
    icon_px: f32,
    ax: SpringScalarNaturalMotionAnimation,
    ay: SpringScalarNaturalMotionAnimation,
    ox: SpringScalarNaturalMotionAnimation,
    dox: SpringScalarNaturalMotionAnimation,
}

impl View {
    fn base(
        comp: &Compositor,
        content: &ContainerVisual,
        kind: Kind,
        base_w: f32,
        icon_px: f32,
    ) -> Result<View> {
        let node = comp.CreateContainerVisual()?;
        node.SetSize(Vector2 {
            X: base_w,
            Y: icon_px,
        })?;
        node.SetCenterPoint(Vector3 {
            X: base_w / 2.0,
            Y: icon_px,
            Z: 0.0,
        })?;
        content.Children()?.InsertAtTop(&node)?;
        Ok(View {
            kind,
            node,
            icon: None,
            dot: None,
            base_w,
            icon_px,
            ax: spring(comp, 0.72, 80)?,
            ay: spring(comp, 0.72, 80)?,
            ox: spring(comp, 0.75, 80)?,
            dox: spring(comp, 0.75, 80)?,
        })
    }

    pub fn app(
        comp: &Compositor,
        content: &ContainerVisual,
        path: String,
        icon_px: f32,
        running: bool,
        dpi: f32,
    ) -> Result<View> {
        let mut v = View::base(comp, content, Kind::App { path }, icon_px, icon_px)?;
        let sprite = comp.CreateSpriteVisual()?;
        let settings = crate::prefs::get();
        let room = ((settings.dock_gap as f32 - 1.5) * dpi).max(0.0);
        let growth = (room / (icon_px * (settings.dock_zoom as f32 / 100.0).max(1.0))).min(0.09);
        sprite.SetCenterPoint(Vector3 {
            X: icon_px / 2.0,
            Y: icon_px / 2.0,
            Z: 0.0,
        })?;
        sprite.SetScale(Vector3 {
            X: 1.0 + growth,
            Y: 1.0 + growth,
            Z: 1.0,
        })?;
        sprite.SetSize(Vector2 {
            X: icon_px,
            Y: icon_px,
        })?;
        sprite.SetBrush(&comp.CreateColorBrushWithColor(Color {
            A: 70,
            R: 200,
            G: 200,
            B: 205,
        })?)?;
        sprite.SetClip(&rounded_clip(comp, icon_px, icon_px, icon_px * 0.23)?)?;
        v.node.Children()?.InsertAtTop(&sprite)?;
        v.icon = Some(sprite);
        if running {
            let d = (4.0 * dpi).round();
            let dot = comp.CreateSpriteVisual()?;
            dot.SetSize(Vector2 { X: d, Y: d })?;
            dot.SetBrush(&comp.CreateColorBrushWithColor(
                if crate::prefs::look(crate::prefs::Role::Dock).dark {
                    Color {
                        A: 225,
                        R: 255,
                        G: 255,
                        B: 255,
                    }
                } else {
                    Color {
                        A: 215,
                        R: 40,
                        G: 40,
                        B: 48,
                    }
                },
            )?)?;
            dot.SetClip(&rounded_clip(comp, d, d, d / 2.0)?)?;
            content.Children()?.InsertAtTop(&dot)?;
            v.dot = Some(dot);
        }
        Ok(v)
    }

    pub fn separator(
        comp: &Compositor,
        content: &ContainerVisual,
        width: f32,
        icon_px: f32,
    ) -> Result<View> {
        let v = View::base(comp, content, Kind::Separator, width, icon_px)?;
        let line = comp.CreateSpriteVisual()?;
        let (lw, lh) = (1.0f32.max((width / 10.0).round()), icon_px * 0.7);
        line.SetSize(Vector2 { X: lw, Y: lh })?;
        line.SetOffset(Vector3 {
            X: (width - lw) / 2.0,
            Y: (icon_px - lh) / 2.0,
            Z: 0.0,
        })?;
        line.SetBrush(&comp.CreateColorBrushWithColor(Color {
            A: 90,
            R: 255,
            G: 255,
            B: 255,
        })?)?;
        v.node.Children()?.InsertAtTop(&line)?;
        Ok(v)
    }

    pub fn set_surface(
        &mut self,
        comp: &Compositor,
        surface: &CompositionDrawingSurface,
    ) -> Result<()> {
        if let Some(sprite) = &self.icon {
            let brush = comp.CreateSurfaceBrushWithSurface(surface)?;
            brush.SetStretch(CompositionStretch::Uniform)?;
            let _ = brush.SetBitmapInterpolationMode(
                windows::UI::Composition::CompositionBitmapInterpolationMode::Linear,
            );
            sprite.SetBrush(&brush)?;
            let _ = sprite.SetClip(None::<&windows::UI::Composition::CompositionClip>);
        }
        Ok(())
    }

    pub fn place(
        &self,
        x: f32,
        w: f32,
        scale: f32,
        y: f32,
        dot_y: f32,
        animate: bool,
    ) -> Result<()> {
        let left = x + w / 2.0 - self.base_w / 2.0;
        let dot_x = x + w / 2.0;
        if animate {
            self.ox.SetFinalValue(&f32_ref(left)?)?;
            self.node
                .StartAnimation(&HSTRING::from("Offset.X"), &self.ox)?;
            self.ax.SetFinalValue(&f32_ref(scale)?)?;
            self.node
                .StartAnimation(&HSTRING::from("Scale.X"), &self.ax)?;
            self.ay.SetFinalValue(&f32_ref(scale)?)?;
            self.node
                .StartAnimation(&HSTRING::from("Scale.Y"), &self.ay)?;
        } else {
            self.stop_animations();
            self.node.SetOpacity(1.0)?;
            self.node.SetOffset(Vector3 {
                X: left,
                Y: y,
                Z: 0.0,
            })?;
            self.node.SetScale(Vector3 {
                X: scale,
                Y: scale,
                Z: 1.0,
            })?;
        }
        if let Some(dot) = &self.dot {
            let half = dot.Size()?.X / 2.0;
            if animate {
                self.dox.SetFinalValue(&f32_ref(dot_x - half)?)?;
                dot.StartAnimation(&HSTRING::from("Offset.X"), &self.dox)?;
            } else {
                dot.SetOffset(Vector3 {
                    X: dot_x - half,
                    Y: dot_y,
                    Z: 0.0,
                })?;
            }
        }
        Ok(())
    }

    fn stop_animations(&self) {
        for p in ["Offset.X", "Offset.Y", "Scale.X", "Scale.Y"] {
            let _ = self.node.StopAnimation(&HSTRING::from(p));
        }
        if let Some(dot) = &self.dot {
            let _ = dot.StopAnimation(&HSTRING::from("Offset.X"));
        }
    }

    pub fn drag_to(&self, left: f32, y: f32) -> Result<()> {
        self.stop_animations();
        self.node.SetOffset(Vector3 {
            X: left,
            Y: y,
            Z: 0.0,
        })?;
        self.node.SetScale(Vector3 {
            X: 1.1,
            Y: 1.1,
            Z: 1.0,
        })?;
        self.node.SetOpacity(0.85)?;
        Ok(())
    }

    /// Launch hop: rise and fall smoothly, then a smaller second hop (~0.7 s).
    pub fn bounce(&self, rest_y: f32) -> Result<()> {
        let comp = self.node.Compositor()?;
        let up = comp.CreateCubicBezierEasingFunction(
            Vector2 { X: 0.2, Y: 0.6 },
            Vector2 { X: 0.4, Y: 1.0 },
        )?;
        let down = comp.CreateCubicBezierEasingFunction(
            Vector2 { X: 0.6, Y: 0.0 },
            Vector2 { X: 0.8, Y: 0.4 },
        )?;
        let h = self.icon_px * 0.45;
        let a = comp.CreateScalarKeyFrameAnimation()?;
        a.InsertKeyFrame(0.0, rest_y)?;
        for (t, v, e) in [
            (0.3, rest_y - h, &up),
            (0.6, rest_y, &down),
            (0.8, rest_y - h * 0.35, &up),
            (1.0, rest_y, &down),
        ] {
            a.InsertKeyFrameWithEasingFunction(t, v, e)?;
        }
        a.SetDuration(ms(700))?;
        self.node.StartAnimation(&HSTRING::from("Offset.Y"), &a)?;
        Ok(())
    }
}
