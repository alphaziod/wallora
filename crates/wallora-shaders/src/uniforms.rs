//! Layout of the uniform blocks of a translated shader (std140 offsets taken from naga), and writing
//! values into a byte buffer by uniform name.

use naga::{AddressSpace, ArraySize, Module, ScalarKind, TypeInner};

#[derive(Debug, Clone, PartialEq)]
pub enum Ty {
    Scalar(ScalarKind),
    Vector(u8, ScalarKind),
    /// Column-major, each column padded to 16 bytes.
    Matrix { columns: u8, rows: u8 },
    Array { base: Box<Ty>, count: u32, stride: u32 },
    Other,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub name: String,
    pub offset: u32,
    pub ty: Ty,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub group: u32,
    pub binding: u32,
    pub size: u32,
    pub members: Vec<Member>,
}

fn ty(module: &Module, h: naga::Handle<naga::Type>) -> Ty {
    match &module.types[h].inner {
        TypeInner::Scalar(s) => Ty::Scalar(s.kind),
        TypeInner::Vector { size, scalar } => Ty::Vector(*size as u8, scalar.kind),
        TypeInner::Matrix { columns, rows, .. } => Ty::Matrix { columns: *columns as u8, rows: *rows as u8 },
        TypeInner::Array { base, size: ArraySize::Constant(n), stride } => {
            Ty::Array { base: Box::new(ty(module, *base)), count: n.get(), stride: *stride }
        }
        _ => Ty::Other,
    }
}

/// Uniform blocks declared by a module.
pub fn blocks(module: &Module) -> Vec<Block> {
    let mut out = Vec::new();
    for (_, var) in module.global_variables.iter() {
        if var.space != AddressSpace::Uniform {
            continue;
        }
        let (Some(rb), TypeInner::Struct { members, span }) = (&var.binding, &module.types[var.ty].inner) else { continue };
        out.push(Block {
            group: rb.group,
            binding: rb.binding,
            size: span.next_multiple_of(16),
            members: members
                .iter()
                .map(|m| Member { name: m.name.clone().unwrap_or_default(), offset: m.offset, ty: ty(module, m.ty) })
                .collect(),
        });
    }
    out
}

fn put(buf: &mut [u8], at: usize, kind: ScalarKind, v: f32) {
    let bytes = match kind {
        ScalarKind::Sint => (v as i32).to_le_bytes(),
        ScalarKind::Uint => (v.max(0.0) as u32).to_le_bytes(),
        ScalarKind::Bool => ((v != 0.0) as u32).to_le_bytes(),
        _ => v.to_le_bytes(),
    };
    if let Some(dst) = buf.get_mut(at..at + 4) {
        dst.copy_from_slice(&bytes);
    }
}

/// Writes `v` (floats; matrices column by column) at `offset`; returns the number of values used.
fn write_ty(buf: &mut [u8], offset: u32, t: &Ty, v: &[f32]) -> usize {
    let o = offset as usize;
    match t {
        Ty::Scalar(k) => {
            if let Some(&x) = v.first() {
                put(buf, o, *k, x);
            }
            1
        }
        Ty::Vector(n, k) => {
            for (i, &x) in v.iter().take(*n as usize).enumerate() {
                put(buf, o + 4 * i, *k, x);
            }
            *n as usize
        }
        Ty::Matrix { columns, rows } => {
            for c in 0..*columns as usize {
                for r in 0..*rows as usize {
                    if let Some(&x) = v.get(c * *rows as usize + r) {
                        put(buf, o + 16 * c + 4 * r, ScalarKind::Float, x);
                    }
                }
            }
            (*columns as usize) * (*rows as usize)
        }
        Ty::Array { base, count, stride } => {
            let mut used = 0;
            for i in 0..*count {
                if used >= v.len() {
                    break;
                }
                used += write_ty(buf, offset + i * stride, base, &v[used..]);
            }
            used
        }
        Ty::Other => 0,
    }
}

impl Block {
    pub fn member(&self, name: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.name == name)
    }

    /// Writes a uniform by name; returns false when the block has no such member.
    pub fn write(&self, buf: &mut [u8], name: &str, v: &[f32]) -> bool {
        match self.member(name) {
            Some(m) => {
                write_ty(buf, m.offset, &m.ty, v);
                true
            }
            None => false,
        }
    }
}
