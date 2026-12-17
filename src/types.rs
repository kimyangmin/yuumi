#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeName {
    Int,
    Float,
    Double,
    Bool,
    Str,
    Named(String),
    List(Box<TypeName>),
    /// 값이 없음 (반환값이 없는 함수). 소스에는 쓸 수 없다.
    Unit,
    /// 반환 타입 추론 중에만 쓰는 자리표시자.
    Unknown,
}

impl TypeName {
    pub fn keyword(&self) -> String {
        let name = match self {
            Self::Int => "int",
            Self::Float => "float",
            Self::Double => "double",
            Self::Bool => "bool",
            Self::Str => "str",
            Self::Named(name) => name.as_str(),
            Self::List(elem) => return format!("{}[]", elem.keyword()),
            Self::Unit => "unit",
            Self::Unknown => "?",
        };
        name.to_string()
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Self::Int | Self::Float | Self::Double)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingMode {
    Owned,
    SharedBorrow,
    MutableBorrow,
}
