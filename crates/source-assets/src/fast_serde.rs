//! Fast raw-bytes `serde` adapters for bulk texture, mesh, and probe buffers.
//!
//! Emits `MessagePack` `bin32` payloads via `bytemuck::cast_slice` / `pod_collect_to_vec`
//! with zero `unsafe` code so multi-hundred-megabyte scenes round-trip at `memcpy` speed.

use std::{fmt, marker::PhantomData};

use bytemuck::Pod;
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeSeq,
};

pub(crate) mod bytes {
    use super::{Deserializer, SeqAccess, Serializer, Visitor, de, fmt};

    pub(crate) fn serialize<S: Serializer>(data: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(data)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
        struct BytesVisitor;
        impl<'de> Visitor<'de> for BytesVisitor {
            type Value = Vec<u8>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a byte buffer")
            }
            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Vec<u8>, E> {
                Ok(v.to_vec())
            }
            fn visit_byte_buf<E: de::Error>(self, v: Vec<u8>) -> Result<Vec<u8>, E> {
                Ok(v)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<u8>, A::Error> {
                let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0));
                while let Some(b) = seq.next_element::<u8>()? {
                    out.push(b);
                }
                Ok(out)
            }
        }
        deserializer.deserialize_byte_buf(BytesVisitor)
    }
}

pub(crate) mod bytes_vec {
    use super::{Deserialize, Deserializer, Serialize, SerializeSeq, Serializer, bytes};

    struct Slice<'a>(&'a [u8]);
    impl Serialize for Slice<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_bytes(self.0)
        }
    }

    struct Owned(Vec<u8>);
    impl<'de> Deserialize<'de> for Owned {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            bytes::deserialize(deserializer).map(Self)
        }
    }

    pub(crate) fn serialize<S: Serializer>(
        list: &[Vec<u8>],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(list.len()))?;
        for item in list {
            seq.serialize_element(&Slice(item))?;
        }
        seq.end()
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<Vec<u8>>, D::Error> {
        let items = Vec::<Owned>::deserialize(deserializer)?;
        Ok(items.into_iter().map(|o| o.0).collect())
    }
}

pub(crate) mod pod_vec {
    use super::{Deserializer, PhantomData, Pod, Serializer, Visitor, de, fmt};

    pub(crate) fn serialize<T: Pod, S: Serializer>(
        data: &[T],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(bytemuck::cast_slice(data))
    }

    pub(crate) fn deserialize<'de, T: Pod, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<T>, D::Error> {
        struct PodVisitor<T>(PhantomData<T>);
        impl<T: Pod> Visitor<'_> for PodVisitor<T> {
            type Value = Vec<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a raw little-endian POD byte slice")
            }
            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Vec<T>, E> {
                let elem = std::mem::size_of::<T>();
                if elem == 0 || !v.len().is_multiple_of(elem) {
                    return Err(E::custom(
                        "POD byte buffer length is not aligned to element size",
                    ));
                }
                let mut out = vec![T::zeroed(); v.len() / elem];
                bytemuck::cast_slice_mut::<T, u8>(&mut out).copy_from_slice(v);
                Ok(out)
            }
            fn visit_byte_buf<E: de::Error>(self, v: Vec<u8>) -> Result<Vec<T>, E> {
                self.visit_bytes(&v)
            }
        }
        deserializer.deserialize_bytes(PodVisitor(PhantomData))
    }
}
