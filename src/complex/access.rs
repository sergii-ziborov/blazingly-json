//! [`Value::as_complex`] and [`DocValue::as_complex`].

use super::{Complex, ComplexPart};
use crate::{DocValue, Value};

impl Value {
    /// The value as a [`Complex<T>`](crate::Complex), read as strictly as the
    /// default `Deserialize`: `[re, im]`, `{"re": .., "im": ..}` (an optional
    /// `"mathjs": "Complex"` beside them), with each part valid for `T` and a
    /// float part also `"NaN"`, `"Infinity"` or `"-Infinity"`. `None` for
    /// anything else. An `f32` part is narrowed from the `f64` the `Value`
    /// holds, unless the number was kept as text (`arbitrary_precision`).
    ///
    /// ```
    /// use blazingly_json::{Complex, Value};
    ///
    /// let value: Value = blazingly_json::from_str(r#"[1.5, "-Infinity"]"#)?;
    /// assert_eq!(value.as_complex::<f64>(), Some(Complex::new(1.5, f64::NEG_INFINITY)));
    /// assert_eq!(value.as_complex::<i32>(), None);
    /// # Ok::<(), blazingly_json::Error>(())
    /// ```
    #[must_use]
    pub fn as_complex<T: ComplexPart>(&self) -> Option<Complex<T>> {
        match self {
            Self::Array(items) => match items.as_slice() {
                [re, im] => Some(Complex::new(
                    T::from_value_part(re)?,
                    T::from_value_part(im)?,
                )),
                _ => None,
            },
            Self::Object(map) => {
                let extra = match map.get("mathjs") {
                    Some(Self::String(tag)) if tag == "Complex" => 1,
                    Some(_) => return None,
                    None => 0,
                };
                if map.len() != 2 + extra {
                    return None;
                }
                Some(Complex::new(
                    T::from_value_part(map.get("re")?)?,
                    T::from_value_part(map.get("im")?)?,
                ))
            }
            _ => None,
        }
    }
}

impl DocValue<'_> {
    /// The value as a [`Complex<T>`](crate::Complex), read in place and as
    /// strictly as the default `Deserialize`: `[re, im]` or
    /// `{"re": .., "im": ..}` (an optional `"mathjs": "Complex"` beside them,
    /// no duplicate or other key), with each part valid for `T` and a float
    /// part also `"NaN"`, `"Infinity"` or `"-Infinity"`. `None` for anything
    /// else. An `f32` part is rounded once from the number's text where the
    /// document keeps it (`arbitrary_precision`), and narrowed from its `f64`
    /// otherwise.
    ///
    /// ```
    /// use blazingly_json::{Complex, Document};
    ///
    /// let doc = Document::parse(r#"{"z":{"re":1,"im":-2},"bad":[1,2,3]}"#)?;
    /// let root = doc.root();
    /// assert_eq!(root.get("z").unwrap().as_complex::<i64>(), Some(Complex::new(1, -2)));
    /// assert_eq!(root.get("bad").unwrap().as_complex::<f64>(), None);
    /// # Ok::<(), blazingly_json::Error>(())
    /// ```
    #[must_use]
    pub fn as_complex<T: ComplexPart>(&self) -> Option<Complex<T>> {
        if self.is_array() {
            if self.len() != Some(2) {
                return None;
            }
            let mut elements = self.elements();
            let re = T::from_doc_part(&elements.next()?)?;
            let im = T::from_doc_part(&elements.next()?)?;
            return Some(Complex::new(re, im));
        }
        if !self.is_object() {
            return None;
        }
        let (mut re, mut im, mut mathjs) = (None, None, false);
        for (name, value) in self.members() {
            let slot = match name {
                "re" => &mut re,
                "im" => &mut im,
                "mathjs" if !mathjs && value.as_str() == Some("Complex") => {
                    mathjs = true;
                    continue;
                }
                _ => return None,
            };
            if slot.is_some() {
                return None;
            }
            *slot = Some(T::from_doc_part(&value)?);
        }
        Some(Complex::new(re?, im?))
    }
}
