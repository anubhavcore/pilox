//! Effect-graph descriptions for Windows.UI.Composition (ARCHITECTURE §8.1), without Win2D.
//!
//! Each node is a small COM object implementing `IGraphicsEffect` + `IGraphicsEffectSource` +
//! `IGraphicsEffectD2D1Interop`. The compositor reads the graph once, in
//! `Compositor::CreateEffectFactory`, compiles it and hands it to DWM; after that these objects
//! are not touched again. Property indices and value types follow the D2D1 effect definitions.
//!
//! Compositor rules learned on build 26340 (each rejected with E_INVALIDARG at factory
//! creation): graphs must be trees (no node with two parents), and a backdrop input cannot be
//! transformed (2D affine), so lens magnification is not expressible.

use windows::core::{implement, IInspectable, Interface, Result, GUID, HSTRING, PCWSTR};
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectSource_Impl, IGraphicsEffect_Impl,
};
use windows::Win32::Foundation::{E_BOUNDS, E_INVALIDARG, E_NOTIMPL};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_BLEND_MODE, D2D1_COMPOSITE_MODE};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1Blend, CLSID_D2D1Border, CLSID_D2D1ColorMatrix, CLSID_D2D1Composite,
    CLSID_D2D1GaussianBlur, CLSID_D2D1Saturation,
};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl, GRAPHICS_EFFECT_PROPERTY_MAPPING,
};
use windows::UI::Composition::CompositionEffectSourceParameter;

/// One D2D effect property value.
#[derive(Clone, Debug, PartialEq)]
enum Prop {
    F32(f32),
    U32(u32),
    Bool(bool),
    /// Matrices (row-major, as D2D lays them out).
    Floats(Vec<f32>),
}

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Effect {
    clsid: GUID,
    name: HSTRING,
    props: Vec<Prop>,
    sources: Vec<IGraphicsEffectSource>,
}

impl IGraphicsEffect_Impl for Effect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self.name.clone())
    }

    /// Names are fixed at construction so the object needs no interior mutability.
    fn SetName(&self, _name: &HSTRING) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IGraphicsEffectSource_Impl for Effect_Impl {}

impl IGraphicsEffectD2D1Interop_Impl for Effect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.clsid)
    }

    /// No property is animated through a brush property set: themes swap whole brushes.
    fn GetNamedPropertyMapping(
        &self,
        _name: &PCWSTR,
        _index: *mut u32,
        _mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        Err(E_INVALIDARG.into())
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.props.len() as u32)
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        let p = self
            .props
            .get(index as usize)
            .ok_or(windows::core::Error::from(E_BOUNDS))?;
        let v: IInspectable = match p {
            Prop::F32(v) => PropertyValue::CreateSingle(*v)?,
            Prop::U32(v) => PropertyValue::CreateUInt32(*v)?,
            Prop::Bool(v) => PropertyValue::CreateBoolean(*v)?,
            Prop::Floats(v) => PropertyValue::CreateSingleArray(v)?,
        };
        v.cast()
    }

    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        self.sources
            .get(index as usize)
            .cloned()
            .ok_or(windows::core::Error::from(E_BOUNDS))
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(self.sources.len() as u32)
    }
}

/// A node of an effect graph: either an effect or a named source parameter that a brush is
/// bound to later with `CompositionEffectBrush::SetSourceParameter`.
#[derive(Clone)]
pub struct Node(IGraphicsEffectSource);

impl Node {
    /// Root of a graph, for `Compositor::CreateEffectFactory`.
    pub fn effect(&self) -> Result<IGraphicsEffect> {
        self.0.cast()
    }
}

fn node(clsid: GUID, name: &str, props: Vec<Prop>, sources: Vec<&Node>) -> Result<Node> {
    let e: IGraphicsEffect = Effect {
        clsid,
        name: HSTRING::from(name),
        props,
        sources: sources.into_iter().map(|n| n.0.clone()).collect(),
    }
    .into();
    Ok(Node(e.cast()?))
}

/// Named input bound to a brush at brush creation time.
pub fn param(name: &str) -> Result<Node> {
    let p = CompositionEffectSourceParameter::Create(&HSTRING::from(name))?;
    Ok(Node(p.cast()?))
}

/// D2D1_GAUSSIANBLUR: 0 standard deviation, 1 optimization, 2 border mode.
pub fn gaussian_blur(name: &str, input: &Node, sigma: f32, hard_border: bool) -> Result<Node> {
    const OPTIMIZATION_BALANCED: u32 = 1;
    node(
        CLSID_D2D1GaussianBlur,
        name,
        vec![
            Prop::F32(sigma),
            Prop::U32(OPTIMIZATION_BALANCED),
            Prop::U32(u32::from(hard_border)),
        ],
        vec![input],
    )
}

/// D2D1_SATURATION: 0 saturation (1 = unchanged).
pub fn saturation(name: &str, input: &Node, amount: f32) -> Result<Node> {
    node(
        CLSID_D2D1Saturation,
        name,
        vec![Prop::F32(amount)],
        vec![input],
    )
}

/// D2D1_COLORMATRIX: 0 the 5x4 matrix (row-major), 1 alpha mode, 2 clamp output.
pub fn color_matrix(name: &str, input: &Node, m: [f32; 20]) -> Result<Node> {
    const ALPHA_MODE_PREMULTIPLIED: u32 = 1;
    node(
        CLSID_D2D1ColorMatrix,
        name,
        vec![
            Prop::Floats(m.to_vec()),
            Prop::U32(ALPHA_MODE_PREMULTIPLIED),
            Prop::Bool(true),
        ],
        vec![input],
    )
}

/// D2D1_BLEND: 0 mode. Measured on build 26340: input 0 acts as the top layer (the blend
/// source), input 1 as the backdrop it is blended onto.
pub fn blend(name: &str, top: &Node, bottom: &Node, mode: D2D1_BLEND_MODE) -> Result<Node> {
    node(
        CLSID_D2D1Blend,
        name,
        vec![Prop::U32(mode.0 as u32)],
        vec![top, bottom],
    )
}

/// D2D1_COMPOSITE: 0 mode. Inputs are drawn bottom to top.
pub fn composite(name: &str, inputs: &[&Node], mode: D2D1_COMPOSITE_MODE) -> Result<Node> {
    node(
        CLSID_D2D1Composite,
        name,
        vec![Prop::U32(mode.0 as u32)],
        inputs.to_vec(),
    )
}

/// D2D1_BORDER: 0 edge mode x, 1 edge mode y. Wrap mode tiles a small input (the acrylic noise)
/// over the whole brush.
pub fn tile(name: &str, input: &Node) -> Result<Node> {
    const EDGE_MODE_WRAP: u32 = 1;
    node(
        CLSID_D2D1Border,
        name,
        vec![Prop::U32(EDGE_MODE_WRAP), Prop::U32(EDGE_MODE_WRAP)],
        vec![input],
    )
}

/// 5x4 matrix (row-major, D2D layout: rows are input R,G,B,A,1; columns output R,G,B,A) that
/// keeps the selected colour channels and alpha.
pub fn channel_matrix(keep: [bool; 3]) -> [f32; 20] {
    let mut m = [0.0; 20];
    for (c, k) in keep.iter().enumerate() {
        if *k {
            m[c * 4 + c] = 1.0;
        }
    }
    m[3 * 4 + 3] = 1.0;
    m
}

/// 5x4 matrix that scales R, G and B by `gain` and keeps alpha (the glass brightness lift;
/// the colour matrix clamps the result).
pub fn brightness_matrix(gain: f32) -> [f32; 20] {
    let mut m = [0.0; 20];
    for c in 0..3 {
        m[c * 4 + c] = gain;
    }
    m[3 * 4 + 3] = 1.0;
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brightness_matrix_scales_rgb_only() {
        let m = brightness_matrix(1.04);
        assert_eq!((m[0], m[5], m[10], m[15]), (1.04, 1.04, 1.04, 1.0));
        assert_eq!(m.iter().filter(|v| **v != 0.0).count(), 4);
    }

    #[test]
    fn channel_matrix_isolates_one_channel() {
        for c in 0..3 {
            let mut keep = [false; 3];
            keep[c] = true;
            let m = channel_matrix(keep);
            for (i, v) in m.iter().enumerate() {
                let (row, col) = (i / 4, i % 4);
                let want = if (row == c && col == c) || (row == 3 && col == 3) {
                    1.0
                } else {
                    0.0
                };
                assert_eq!(*v, want, "channel {c} index {i}");
            }
        }
        // The three channel matrices sum to identity on RGB, so Composite(Plus) of the three
        // branches reproduces the source colour where the branches agree.
        for c in 0..3 {
            let s: f32 = [[true, false, false], [false, true, true]]
                .iter()
                .map(|k| channel_matrix(*k)[c * 4 + c])
                .sum();
            assert_eq!(s, 1.0);
        }
    }
}
