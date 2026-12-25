//! Ported from `@angular/compiler`, `src/schema/dom_element_schema_registry.ts` and
//! `SchemaMetadata` of `src/core.ts`.
//!
//! Not part of the port: `securityContext`, which `oxc_angular_compiler::schema` has.
//! `normalizeAnimationStyleProperty` and `normalizeAnimationStyleValue`, which nothing calls. The
//! types of the properties, which no method reads.

use std::borrow::Cow;
use std::iter;
use std::sync::LazyLock;

use rustc_hash::{FxHashMap, FxHashSet};

use oxc_angular_compiler::parser::html::split_ns_name;

use crate::changes::{Change, Changes};
use crate::directive_matching::to_lower_case;

/// A schema of `@Component.schemas` or `@NgModule.schemas`. There are only these two.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SchemaMetadata {
    /// `CUSTOM_ELEMENTS_SCHEMA`: any element with a `-` in its name may have any property.
    CustomElements,
    /// `NO_ERRORS_SCHEMA`: anything goes.
    NoErrors,
}

impl SchemaMetadata {
    /// The name in upstream's object.
    pub fn name(self) -> &'static str {
        match self {
            Self::CustomElements => "custom-elements",
            Self::NoErrors => "no-errors-schema",
        }
    }
}

/// The tag name as the schema has it.
fn normalize_tag_name(tag_name: &str, changes: Changes) -> Cow<'_, str> {
    let tag_name_lower = to_lower_case(tag_name);
    if !changes.has(Change::NamespacesOfTagNames) {
        return tag_name_lower;
    }
    let (namespace, name) = split_ns_name(&tag_name_lower);
    if namespace.is_none_or(|namespace| matches!(namespace, "svg" | "math")) {
        return tag_name_lower;
    }
    let start = tag_name_lower.len() - name.len();
    match tag_name_lower {
        Cow::Borrowed(tag_name) => Cow::Borrowed(&tag_name[start..]),
        Cow::Owned(tag_name) => Cow::Owned(tag_name[start..].to_string()),
    }
}

/// The DOM schema. It encodes inheritance, properties, and events.
///
/// Each line represents one kind of element, as `element1,element2,...^parentElement|properties`.
/// All elements of a line have the same properties, and those of the parent. The parent is a line
/// further up.
///
/// The properties are separated by commas. A prefix designates the type:
///
/// - (no prefix): property is a string.
/// - `*`: property represents an event.
/// - `!`: property is a boolean.
/// - `#`: property is a number.
/// - `%`: property is an object.
///
/// This is upstream's `SCHEMA`, line by line.
//
// =================================================================================================
// =========== S T O P   -  S T O P   -  S T O P   -  S T O P   -  S T O P   -  S T O P  ===========
// =================================================================================================
//
//                       DO NOT EDIT THIS DOM SCHEMA WITHOUT A SECURITY REVIEW!
//
// Newly added properties must be security reviewed and assigned an appropriate `SecurityContext` in
// `dom_security_schema.rs` of `oxc_angular_compiler`. They only ever come from upstream.
//
// =================================================================================================
const SCHEMA: [&str; 185] = [
    "[Element]|textContent,%ariaActiveDescendantElement,%ariaAtomic,%ariaAutoComplete,%ariaBusy,%ariaChecked,%ariaColCount,%ariaColIndex,%ariaColIndexText,%ariaColSpan,%ariaControlsElements,%ariaCurrent,%ariaDescribedByElements,%ariaDescription,%ariaDetailsElements,%ariaDisabled,%ariaErrorMessageElements,%ariaExpanded,%ariaFlowToElements,%ariaHasPopup,%ariaHidden,%ariaInvalid,%ariaKeyShortcuts,%ariaLabel,%ariaLabelledByElements,%ariaLevel,%ariaLive,%ariaModal,%ariaMultiLine,%ariaMultiSelectable,%ariaOrientation,%ariaOwnsElements,%ariaPlaceholder,%ariaPosInSet,%ariaPressed,%ariaReadOnly,%ariaRelevant,%ariaRequired,%ariaRoleDescription,%ariaRowCount,%ariaRowIndex,%ariaRowIndexText,%ariaRowSpan,%ariaSelected,%ariaSetSize,%ariaSort,%ariaValueMax,%ariaValueMin,%ariaValueNow,%ariaValueText,%classList,className,elementTiming,id,innerHTML,*beforecopy,*beforecut,*beforepaste,*fullscreenchange,*fullscreenerror,*search,*webkitfullscreenchange,*webkitfullscreenerror,outerHTML,%part,#scrollLeft,#scrollTop,slot,*message,*mozfullscreenchange,*mozfullscreenerror,*mozpointerlockchange,*mozpointerlockerror,*webglcontextcreationerror,*webglcontextlost,*webglcontextrestored",
    "[HTMLElement]^[Element]|accessKey,autocapitalize,!autofocus,contentEditable,dir,!draggable,enterKeyHint,!hidden,!inert,innerText,inputMode,lang,nonce,*abort,*animationend,*animationiteration,*animationstart,*auxclick,*beforexrselect,*blur,*cancel,*canplay,*canplaythrough,*change,*click,*close,*contextmenu,*copy,*cuechange,*cut,*dblclick,*drag,*dragend,*dragenter,*dragleave,*dragover,*dragstart,*drop,*durationchange,*emptied,*ended,*error,*focus,*formdata,*gotpointercapture,*input,*invalid,*keydown,*keypress,*keyup,*load,*loadeddata,*loadedmetadata,*loadstart,*lostpointercapture,*mousedown,*mouseenter,*mouseleave,*mousemove,*mouseout,*mouseover,*mouseup,*mousewheel,*paste,*pause,*play,*playing,*pointercancel,*pointerdown,*pointerenter,*pointerleave,*pointermove,*pointerout,*pointerover,*pointerrawupdate,*pointerup,*progress,*ratechange,*reset,*resize,*scroll,*securitypolicyviolation,*seeked,*seeking,*select,*selectionchange,*selectstart,*slotchange,*stalled,*submit,*suspend,*timeupdate,*toggle,*transitioncancel,*transitionend,*transitionrun,*transitionstart,*volumechange,*waiting,*webkitanimationend,*webkitanimationiteration,*webkitanimationstart,*webkittransitionend,*wheel,outerText,popover,!spellcheck,%style,#tabIndex,title,!translate,virtualKeyboardPolicy",
    "abbr,address,article,aside,b,bdi,bdo,cite,content,code,dd,dfn,dt,em,figcaption,figure,footer,header,hgroup,i,kbd,main,mark,nav,noscript,rb,rp,rt,rtc,ruby,s,samp,search,section,small,strong,sub,sup,u,var,wbr^[HTMLElement]|accessKey,autocapitalize,!autofocus,contentEditable,dir,!draggable,enterKeyHint,!hidden,innerText,inputMode,lang,nonce,*abort,*animationend,*animationiteration,*animationstart,*auxclick,*beforexrselect,*blur,*cancel,*canplay,*canplaythrough,*change,*click,*close,*contextmenu,*copy,*cuechange,*cut,*dblclick,*drag,*dragend,*dragenter,*dragleave,*dragover,*dragstart,*drop,*durationchange,*emptied,*ended,*error,*focus,*formdata,*gotpointercapture,*input,*invalid,*keydown,*keypress,*keyup,*load,*loadeddata,*loadedmetadata,*loadstart,*lostpointercapture,*mousedown,*mouseenter,*mouseleave,*mousemove,*mouseout,*mouseover,*mouseup,*mousewheel,*paste,*pause,*play,*playing,*pointercancel,*pointerdown,*pointerenter,*pointerleave,*pointermove,*pointerout,*pointerover,*pointerrawupdate,*pointerup,*progress,*ratechange,*reset,*resize,*scroll,*securitypolicyviolation,*seeked,*seeking,*select,*selectionchange,*selectstart,*slotchange,*stalled,*submit,*suspend,*timeupdate,*toggle,*transitioncancel,*transitionend,*transitionrun,*transitionstart,*volumechange,*waiting,*webkitanimationend,*webkitanimationiteration,*webkitanimationstart,*webkittransitionend,*wheel,outerText,!spellcheck,%style,#tabIndex,title,!translate,virtualKeyboardPolicy",
    "media^[HTMLElement]|!autoplay,!controls,%controlsList,%crossOrigin,#currentTime,!defaultMuted,#defaultPlaybackRate,!disableRemotePlayback,!loop,!muted,*encrypted,*waitingforkey,#playbackRate,preload,!preservesPitch,src,%srcObject,#volume",
    ":svg:^[HTMLElement]|!autofocus,nonce,*abort,*animationend,*animationiteration,*animationstart,*auxclick,*beforexrselect,*blur,*cancel,*canplay,*canplaythrough,*change,*click,*close,*contextmenu,*copy,*cuechange,*cut,*dblclick,*drag,*dragend,*dragenter,*dragleave,*dragover,*dragstart,*drop,*durationchange,*emptied,*ended,*error,*focus,*formdata,*gotpointercapture,*input,*invalid,*keydown,*keypress,*keyup,*load,*loadeddata,*loadedmetadata,*loadstart,*lostpointercapture,*mousedown,*mouseenter,*mouseleave,*mousemove,*mouseout,*mouseover,*mouseup,*mousewheel,*paste,*pause,*play,*playing,*pointercancel,*pointerdown,*pointerenter,*pointerleave,*pointermove,*pointerout,*pointerover,*pointerrawupdate,*pointerup,*progress,*ratechange,*reset,*resize,*scroll,*securitypolicyviolation,*seeked,*seeking,*select,*selectionchange,*selectstart,*slotchange,*stalled,*submit,*suspend,*timeupdate,*toggle,*transitioncancel,*transitionend,*transitionrun,*transitionstart,*volumechange,*waiting,*webkitanimationend,*webkitanimationiteration,*webkitanimationstart,*webkittransitionend,*wheel,%style,#tabIndex",
    ":svg:graphics^:svg:|",
    ":svg:animation^:svg:|*begin,*end,*repeat",
    ":svg:geometry^:svg:|",
    ":svg:componentTransferFunction^:svg:|",
    ":svg:gradient^:svg:|",
    ":svg:textContent^:svg:graphics|",
    ":svg:textPositioning^:svg:textContent|",
    "a^[HTMLElement]|charset,coords,download,hash,host,hostname,href,hreflang,name,password,pathname,ping,port,protocol,referrerPolicy,rel,%relList,rev,search,shape,target,text,type,username",
    "area^[HTMLElement]|alt,coords,download,hash,host,hostname,href,!noHref,password,pathname,ping,port,protocol,referrerPolicy,rel,%relList,search,shape,target,username",
    "audio^media|",
    "br^[HTMLElement]|clear",
    "base^[HTMLElement]|href,target",
    "body^[HTMLElement]|aLink,background,bgColor,link,*afterprint,*beforeprint,*beforeunload,*blur,*error,*focus,*hashchange,*languagechange,*load,*message,*messageerror,*offline,*online,*pagehide,*pageshow,*popstate,*rejectionhandled,*resize,*scroll,*storage,*unhandledrejection,*unload,text,vLink",
    "button^[HTMLElement]|!disabled,formAction,formEnctype,formMethod,!formNoValidate,formTarget,name,popoverTargetAction,%popoverTargetElement,type,value",
    "canvas^[HTMLElement]|#height,#width",
    "content^[HTMLElement]|select",
    "dl^[HTMLElement]|!compact",
    "data^[HTMLElement]|value",
    "datalist^[HTMLElement]|",
    "details^[HTMLElement]|!open",
    "dialog^[HTMLElement]|!open,returnValue",
    "dir^[HTMLElement]|!compact",
    "div^[HTMLElement]|align",
    "embed^[HTMLElement]|align,height,name,src,type,width",
    "fieldset^[HTMLElement]|!disabled,name",
    "font^[HTMLElement]|color,face,size",
    "form^[HTMLElement]|acceptCharset,action,autocomplete,encoding,enctype,method,name,!noValidate,target",
    "frame^[HTMLElement]|frameBorder,longDesc,marginHeight,marginWidth,name,!noResize,scrolling,src",
    "frameset^[HTMLElement]|cols,*afterprint,*beforeprint,*beforeunload,*blur,*error,*focus,*hashchange,*languagechange,*load,*message,*messageerror,*offline,*online,*pagehide,*pageshow,*popstate,*rejectionhandled,*resize,*scroll,*storage,*unhandledrejection,*unload,rows",
    "geolocation^[HTMLElement]|accuracymode,!autolocate,*location,*promptaction,*promptdismiss,*validationstatuschange,!watch",
    "hr^[HTMLElement]|align,color,!noShade,size,width",
    "head^[HTMLElement]|",
    "h1,h2,h3,h4,h5,h6^[HTMLElement]|align",
    "html^[HTMLElement]|version",
    "iframe^[HTMLElement]|align,allow,!allowFullscreen,!allowPaymentRequest,csp,!credentialless,frameBorder,height,loading,longDesc,marginHeight,marginWidth,name,referrerPolicy,%sandbox,scrolling,src,srcdoc,width",
    "img^[HTMLElement]|align,alt,border,%crossOrigin,decoding,#height,#hspace,!isMap,loading,longDesc,lowsrc,name,referrerPolicy,sizes,src,srcset,useMap,#vspace,#width",
    "input^[HTMLElement]|accept,align,alt,autocomplete,!checked,!defaultChecked,defaultValue,dirName,!disabled,%files,formAction,formEnctype,formMethod,!formNoValidate,formTarget,#height,!incremental,!indeterminate,max,#maxLength,min,#minLength,!multiple,name,pattern,placeholder,popoverTargetAction,%popoverTargetElement,!readOnly,!required,selectionDirection,#selectionEnd,#selectionStart,#size,src,step,type,useMap,value,%valueAsDate,#valueAsNumber,#width",
    "li^[HTMLElement]|type,#value",
    "label^[HTMLElement]|htmlFor",
    "legend^[HTMLElement]|align",
    "link^[HTMLElement]|as,charset,%crossOrigin,!disabled,href,hreflang,imageSizes,imageSrcset,integrity,media,referrerPolicy,rel,%relList,rev,%sizes,target,type",
    "map^[HTMLElement]|name",
    "marquee^[HTMLElement]|behavior,bgColor,direction,height,#hspace,#loop,#scrollAmount,#scrollDelay,!trueSpeed,#vspace,width",
    "menu^[HTMLElement]|!compact",
    "meta^[HTMLElement]|content,httpEquiv,media,name,scheme",
    "meter^[HTMLElement]|#high,#low,#max,#min,#optimum,#value",
    "ins,del^[HTMLElement]|cite,dateTime",
    "ol^[HTMLElement]|!compact,!reversed,#start,type",
    "object^[HTMLElement]|align,archive,border,code,codeBase,codeType,data,!declare,height,#hspace,name,standby,type,useMap,#vspace,width",
    "optgroup^[HTMLElement]|!disabled,label",
    "option^[HTMLElement]|!defaultSelected,!disabled,label,!selected,text,value",
    "output^[HTMLElement]|defaultValue,%htmlFor,name,value",
    "p^[HTMLElement]|align",
    "param^[HTMLElement]|name,type,value,valueType",
    "picture^[HTMLElement]|",
    "pre^[HTMLElement]|#width",
    "progress^[HTMLElement]|#max,#value",
    "q,blockquote,cite^[HTMLElement]|",
    "script^[HTMLElement]|!async,charset,%crossOrigin,!defer,event,htmlFor,integrity,!noModule,%referrerPolicy,src,text,type",
    "select^[HTMLElement]|autocomplete,!disabled,#length,!multiple,name,!required,#selectedIndex,#size,value",
    "selectedcontent^[HTMLElement]|",
    "slot^[HTMLElement]|name",
    "source^[HTMLElement]|#height,media,sizes,src,srcset,type,#width",
    "span^[HTMLElement]|",
    "style^[HTMLElement]|!disabled,media,type",
    "search^[HTMLELement]|",
    "caption^[HTMLElement]|align",
    "th,td^[HTMLElement]|abbr,align,axis,bgColor,ch,chOff,#colSpan,headers,height,!noWrap,#rowSpan,scope,vAlign,width",
    "col,colgroup^[HTMLElement]|align,ch,chOff,#span,vAlign,width",
    "table^[HTMLElement]|align,bgColor,border,%caption,cellPadding,cellSpacing,frame,rules,summary,%tFoot,%tHead,width",
    "tr^[HTMLElement]|align,bgColor,ch,chOff,vAlign",
    "tfoot,thead,tbody^[HTMLElement]|align,ch,chOff,vAlign",
    "template^[HTMLElement]|",
    "textarea^[HTMLElement]|autocomplete,#cols,defaultValue,dirName,!disabled,#maxLength,#minLength,name,placeholder,!readOnly,!required,#rows,selectionDirection,#selectionEnd,#selectionStart,value,wrap",
    "time^[HTMLElement]|dateTime",
    "title^[HTMLElement]|text",
    "track^[HTMLElement]|!default,kind,label,src,srclang",
    "ul^[HTMLElement]|!compact,type",
    "unknown^[HTMLElement]|",
    "video^media|!disablePictureInPicture,#height,*enterpictureinpicture,*leavepictureinpicture,!playsInline,poster,#width",
    ":svg:a^:svg:graphics|",
    ":svg:animate^:svg:animation|",
    ":svg:animateMotion^:svg:animation|",
    ":svg:animateTransform^:svg:animation|",
    ":svg:circle^:svg:geometry|",
    ":svg:clipPath^:svg:graphics|",
    ":svg:defs^:svg:graphics|",
    ":svg:desc^:svg:|",
    ":svg:discard^:svg:|",
    ":svg:ellipse^:svg:geometry|",
    ":svg:feBlend^:svg:|",
    ":svg:feColorMatrix^:svg:|",
    ":svg:feComponentTransfer^:svg:|",
    ":svg:feComposite^:svg:|",
    ":svg:feConvolveMatrix^:svg:|",
    ":svg:feDiffuseLighting^:svg:|",
    ":svg:feDisplacementMap^:svg:|",
    ":svg:feDistantLight^:svg:|",
    ":svg:feDropShadow^:svg:|",
    ":svg:feFlood^:svg:|",
    ":svg:feFuncA^:svg:componentTransferFunction|",
    ":svg:feFuncB^:svg:componentTransferFunction|",
    ":svg:feFuncG^:svg:componentTransferFunction|",
    ":svg:feFuncR^:svg:componentTransferFunction|",
    ":svg:feGaussianBlur^:svg:|",
    ":svg:feImage^:svg:|",
    ":svg:feMerge^:svg:|",
    ":svg:feMergeNode^:svg:|",
    ":svg:feMorphology^:svg:|",
    ":svg:feOffset^:svg:|",
    ":svg:fePointLight^:svg:|",
    ":svg:feSpecularLighting^:svg:|",
    ":svg:feSpotLight^:svg:|",
    ":svg:feTile^:svg:|",
    ":svg:feTurbulence^:svg:|",
    ":svg:filter^:svg:|",
    ":svg:foreignObject^:svg:graphics|",
    ":svg:g^:svg:graphics|",
    ":svg:image^:svg:graphics|decoding",
    ":svg:line^:svg:geometry|",
    ":svg:linearGradient^:svg:gradient|",
    ":svg:mpath^:svg:|",
    ":svg:marker^:svg:|",
    ":svg:mask^:svg:|",
    ":svg:metadata^:svg:|",
    ":svg:path^:svg:geometry|",
    ":svg:pattern^:svg:|",
    ":svg:polygon^:svg:geometry|",
    ":svg:polyline^:svg:geometry|",
    ":svg:radialGradient^:svg:gradient|",
    ":svg:rect^:svg:geometry|",
    ":svg:svg^:svg:graphics|#currentScale,#zoomAndPan",
    ":svg:script^:svg:|type",
    ":svg:set^:svg:animation|",
    ":svg:stop^:svg:|",
    ":svg:style^:svg:|!disabled,media,title,type",
    ":svg:switch^:svg:graphics|",
    ":svg:symbol^:svg:|",
    ":svg:tspan^:svg:textPositioning|",
    ":svg:text^:svg:textPositioning|",
    ":svg:textPath^:svg:textContent|",
    ":svg:title^:svg:|",
    ":svg:use^:svg:graphics|",
    ":svg:view^:svg:|#zoomAndPan",
    "data^[HTMLElement]|value",
    "keygen^[HTMLElement]|!autofocus,challenge,!disabled,form,keytype,name",
    "menuitem^[HTMLElement]|type,label,icon,!disabled,!checked,radiogroup,!default",
    "summary^[HTMLElement]|",
    "time^[HTMLElement]|dateTime",
    ":svg:cursor^:svg:|",
    ":math:^[HTMLElement]|!autofocus,nonce,*abort,*animationend,*animationiteration,*animationstart,*auxclick,*beforeinput,*beforematch,*beforetoggle,*beforexrselect,*blur,*cancel,*canplay,*canplaythrough,*change,*click,*close,*contentvisibilityautostatechange,*contextlost,*contextmenu,*contextrestored,*copy,*cuechange,*cut,*dblclick,*drag,*dragend,*dragenter,*dragleave,*dragover,*dragstart,*drop,*durationchange,*emptied,*ended,*error,*focus,*formdata,*gotpointercapture,*input,*invalid,*keydown,*keypress,*keyup,*load,*loadeddata,*loadedmetadata,*loadstart,*lostpointercapture,*mousedown,*mouseenter,*mouseleave,*mousemove,*mouseout,*mouseover,*mouseup,*mousewheel,*paste,*pause,*play,*playing,*pointercancel,*pointerdown,*pointerenter,*pointerleave,*pointermove,*pointerout,*pointerover,*pointerrawupdate,*pointerup,*progress,*ratechange,*reset,*resize,*scroll,*scrollend,*securitypolicyviolation,*seeked,*seeking,*select,*selectionchange,*selectstart,*slotchange,*stalled,*submit,*suspend,*timeupdate,*toggle,*transitioncancel,*transitionend,*transitionrun,*transitionstart,*volumechange,*waiting,*webkitanimationend,*webkitanimationiteration,*webkitanimationstart,*webkittransitionend,*wheel,%style,#tabIndex",
    ":math:math^:math:|",
    ":math:maction^:math:|",
    ":math:menclose^:math:|",
    ":math:merror^:math:|",
    ":math:mfenced^:math:|",
    ":math:mfrac^:math:|",
    ":math:mi^:math:|",
    ":math:mmultiscripts^:math:|",
    ":math:mn^:math:|",
    ":math:mo^:math:|",
    ":math:mover^:math:|",
    ":math:mpadded^:math:|",
    ":math:mphantom^:math:|",
    ":math:mroot^:math:|",
    ":math:mrow^:math:|",
    ":math:ms^:math:|",
    ":math:mspace^:math:|",
    ":math:msqrt^:math:|",
    ":math:mstyle^:math:|",
    ":math:msub^:math:|",
    ":math:msubsup^:math:|",
    ":math:msup^:math:|",
    ":math:mtable^:math:|",
    ":math:mtd^:math:|",
    ":math:mtext^:math:|",
    ":math:mtr^:math:|",
    ":math:munder^:math:|",
    ":math:munderover^:math:|",
    ":math:semantics^:math:|",
];

/// The property that an attribute stands for: `_ATTR_TO_PROP`.
fn attr_to_prop(name: &str) -> Option<&'static str> {
    Some(match name {
        "class" => "className",
        "for" => "htmlFor",
        "formaction" => "formAction",
        "innerHtml" => "innerHTML",
        "readonly" => "readOnly",
        "tabindex" => "tabIndex",

        // https://www.w3.org/TR/wai-aria-1.3/#accessibilityroleandproperties-correspondence
        "aria-activedescendant" => "ariaActiveDescendantElement",
        "aria-atomic" => "ariaAtomic",
        "aria-autocomplete" => "ariaAutoComplete",
        "aria-busy" => "ariaBusy",
        "aria-checked" => "ariaChecked",
        "aria-colcount" => "ariaColCount",
        "aria-colindex" => "ariaColIndex",
        "aria-colindextext" => "ariaColIndexText",
        "aria-colspan" => "ariaColSpan",
        "aria-controls" => "ariaControlsElements",
        "aria-current" => "ariaCurrent",
        "aria-describedby" => "ariaDescribedByElements",
        "aria-description" => "ariaDescription",
        "aria-details" => "ariaDetailsElements",
        "aria-disabled" => "ariaDisabled",
        "aria-errormessage" => "ariaErrorMessageElements",
        "aria-expanded" => "ariaExpanded",
        "aria-flowto" => "ariaFlowToElements",
        "aria-haspopup" => "ariaHasPopup",
        "aria-hidden" => "ariaHidden",
        "aria-invalid" => "ariaInvalid",
        "aria-keyshortcuts" => "ariaKeyShortcuts",
        "aria-label" => "ariaLabel",
        "aria-labelledby" => "ariaLabelledByElements",
        "aria-level" => "ariaLevel",
        "aria-live" => "ariaLive",
        "aria-modal" => "ariaModal",
        "aria-multiline" => "ariaMultiLine",
        "aria-multiselectable" => "ariaMultiSelectable",
        "aria-orientation" => "ariaOrientation",
        "aria-owns" => "ariaOwnsElements",
        "aria-placeholder" => "ariaPlaceholder",
        "aria-posinset" => "ariaPosInSet",
        "aria-pressed" => "ariaPressed",
        "aria-readonly" => "ariaReadOnly",
        "aria-required" => "ariaRequired",
        "aria-roledescription" => "ariaRoleDescription",
        "aria-rowcount" => "ariaRowCount",
        "aria-rowindex" => "ariaRowIndex",
        "aria-rowindextext" => "ariaRowIndexText",
        "aria-rowspan" => "ariaRowSpan",
        "aria-selected" => "ariaSelected",
        "aria-setsize" => "ariaSetSize",
        "aria-sort" => "ariaSort",
        "aria-valuemax" => "ariaValueMax",
        "aria-valuemin" => "ariaValueMin",
        "aria-valuenow" => "ariaValueNow",
        "aria-valuetext" => "ariaValueText",
        _ => return None,
    })
}

/// An index into [`Schema::types`].
type TypeId = usize;

/// A line of [`SCHEMA`].
struct ElementType {
    parent: Option<TypeId>,
    /// The properties that the parent does not have.
    properties: Vec<&'static str>,
    /// The events that the parent does not have.
    events: Vec<&'static str>,
}

/// What upstream's constructor makes of [`SCHEMA`]. Upstream copies the properties of the parent to
/// each type; here a type has its own ones and is asked together with its ancestors.
struct Schema {
    types: Vec<ElementType>,
    /// The elements with their types, in the order they first appear in.
    elements: Vec<(Cow<'static, str>, TypeId)>,
    /// The places in `elements`.
    index: FxHashMap<Cow<'static, str>, usize>,
    /// The type of elements that are not in the schema.
    unknown: TypeId,
    properties: FxHashSet<(TypeId, &'static str)>,
    /// All events of all elements: `_allKnownEvents`.
    events: FxHashSet<&'static str>,
}

static REGISTRY: LazyLock<Schema> = LazyLock::new(Schema::new);

impl Schema {
    fn new() -> Self {
        let mut schema = Self {
            types: Vec::with_capacity(SCHEMA.len()),
            elements: Vec::new(),
            index: FxHashMap::default(),
            unknown: 0,
            properties: FxHashSet::default(),
            events: FxHashSet::default(),
        };
        let mut known_events: FxHashSet<(TypeId, &str)> = FxHashSet::default();
        for (id, encoded_type) in SCHEMA.into_iter().enumerate() {
            let (names, properties) = encoded_type.split_once('|').unwrap_or((encoded_type, ""));
            let (type_names, super_name) = names.split_once('^').unwrap_or((names, ""));
            for tag in type_names.split(',').map(to_lower_case) {
                if let Some(&place) = schema.index.get(&tag) {
                    schema.elements[place].1 = id;
                } else {
                    schema.index.insert(tag.clone(), schema.elements.len());
                    schema.elements.push((tag, id));
                }
            }
            let parent = schema.type_of(&to_lower_case(super_name));
            schema.types.push(ElementType { parent, properties: Vec::new(), events: Vec::new() });
            for property in properties.split(',').filter(|property| !property.is_empty()) {
                if let Some(event) = property.strip_prefix('*') {
                    if schema.ancestors(id).all(|id| !known_events.contains(&(id, event))) {
                        known_events.insert((id, event));
                        schema.events.insert(event);
                        schema.types[id].events.push(event);
                    }
                    continue;
                }
                let property = property.strip_prefix(['!', '#', '%']).unwrap_or(property);
                if !schema.has_property(id, property) {
                    schema.properties.insert((id, property));
                    schema.types[id].properties.push(property);
                }
            }
        }
        schema.unknown = schema.type_of("unknown").unwrap_or_default();
        schema
    }

    fn type_of(&self, tag: &str) -> Option<TypeId> {
        self.index.get(tag).map(|&place| self.elements[place].1)
    }

    /// A type and the types it inherits from, from the most to the least specific one.
    fn ancestors(&self, id: TypeId) -> impl Iterator<Item = TypeId> {
        iter::successors(Some(id), |&id| self.types[id].parent)
    }

    fn has_property(&self, id: TypeId, property: &str) -> bool {
        self.ancestors(id).any(|id| self.properties.contains(&(id, property)))
    }

    /// A list of a type with what it inherits, which comes first.
    fn inherited(
        &self,
        id: TypeId,
        list: impl Fn(&ElementType) -> &[&'static str],
    ) -> Vec<&'static str> {
        let mut lists: Vec<_> = self.ancestors(id).map(|id| list(&self.types[id])).collect();
        lists.reverse();
        lists.concat()
    }
}

/// The elements, properties and events of the DOM.
///
/// All methods take the names as the template has them and do upstream's normalization. The table
/// is the same for every program: it is made once, on first use. An instance only knows what the
/// version of Angular does not have of it.
#[derive(Clone, Copy, Debug, Default)]
pub struct DomElementSchemaRegistry {
    changes: Changes,
}

impl DomElementSchemaRegistry {
    /// The schema of a version.
    pub const fn new(changes: Changes) -> Self {
        Self { changes }
    }

    /// The type of an element, if the version knows it.
    fn type_of(self, normalized_tag: &str) -> Option<TypeId> {
        let since = match normalized_tag {
            "search" => Some(Change::SearchElement),
            "selectedcontent" => Some(Change::SelectedContentElement),
            "geolocation" => Some(Change::GeolocationElement),
            _ => None,
        };
        since
            .is_none_or(|since| self.changes.has(since))
            .then(|| REGISTRY.type_of(normalized_tag))
            .flatten()
    }

    /// `isNgContainer(tagName) || isNgContent(tagName) || isNgTemplate(tagName)`
    fn is_angular_element(self, tag_name: &str) -> bool {
        match split_ns_name(tag_name).1 {
            "ng-container" | "ng-content" => true,
            "ng-template" => self.changes.has(Change::NgTemplateTypes),
            _ => false,
        }
    }

    /// Whether the version knows a property.
    fn knows_property(self, name: &str) -> bool {
        let since = match name {
            "popover" | "popoverTargetElement" | "popoverTargetAction" => Change::PopoverProperties,
            "credentialless" => Change::CredentiallessIframes,
            "ariaInvalid" => Change::AriaInvalidProperty,
            "ariaActiveDescendantElement"
            | "ariaColIndexText"
            | "ariaControlsElements"
            | "ariaDescribedByElements"
            | "ariaDetailsElements"
            | "ariaErrorMessageElements"
            | "ariaFlowToElements"
            | "ariaLabelledByElements"
            | "ariaOwnsElements"
            | "ariaRowIndexText" => Change::AriaElementProperties,
            _ => return true,
        };
        self.changes.has(since)
    }

    /// Whether an element of a tag name has a property.
    pub fn has_property(self, tag_name: &str, prop_name: &str, schemas: &[SchemaMetadata]) -> bool {
        if schemas.contains(&SchemaMetadata::NoErrors) {
            return true;
        }
        let normalized_tag = normalize_tag_name(tag_name, self.changes);
        if normalized_tag.contains('-') {
            if self.is_angular_element(&normalized_tag) {
                return false;
            }
            if schemas.contains(&SchemaMetadata::CustomElements) {
                // Can't tell now as we don't know which properties a custom element will get
                // once it is instantiated
                return true;
            }
        }
        let element = self.type_of(&normalized_tag).unwrap_or(REGISTRY.unknown);
        REGISTRY.has_property(element, prop_name) && self.knows_property(prop_name)
    }

    /// Whether there is an element of a tag name.
    pub fn has_element(self, tag_name: &str, schemas: &[SchemaMetadata]) -> bool {
        if schemas.contains(&SchemaMetadata::NoErrors) {
            return true;
        }
        let normalized_tag = normalize_tag_name(tag_name, self.changes);
        if normalized_tag.contains('-')
            && (self.is_angular_element(&normalized_tag)
                // Allow any custom elements
                || schemas.contains(&SchemaMetadata::CustomElements))
        {
            return true;
        }
        self.type_of(&normalized_tag).is_some()
    }

    /// The property that an attribute name such as `class` or `for` stands for. A name without one
    /// is returned as it is.
    pub fn get_mapped_prop_name(self, prop_name: &str) -> &str {
        let since = match prop_name {
            "aria-activedescendant"
            | "aria-colindextext"
            | "aria-controls"
            | "aria-describedby"
            | "aria-description"
            | "aria-details"
            | "aria-errormessage"
            | "aria-flowto"
            | "aria-labelledby"
            | "aria-owns"
            | "aria-rowindextext" => Some(Change::AriaElementProperties),
            _ if prop_name.starts_with("aria-") => Some(Change::AriaPropertyBindings),
            _ => None,
        };
        if since.is_some_and(|since| !self.changes.has(since)) {
            return prop_name;
        }
        attr_to_prop(prop_name).unwrap_or(prop_name)
    }

    /// Why a property may not be bound: the message for `on*` properties.
    pub fn validate_property(self, name: &str) -> Option<String> {
        if !self.changes.has(Change::EventPropertyErrors) {
            return None;
        }
        let mut local_name = name;
        if self.changes.has(Change::LocalNamesOfEventProperties) {
            if name.starts_with(':') {
                return Some(format!(
                    "Invalid property name '{name}'. Property names cannot start with a colon."
                ));
            }
            local_name = name.rsplit(':').next().unwrap_or(name);
        }
        let event = event_of_handler(local_name)?;
        Some(format!(
            "Binding to event property '{name}' is disallowed for security reasons, \
             please use ({event})=...\n\
             If '{name}' is a directive input, make sure the directive is imported by the \
             current module."
        ))
    }

    /// Why an attribute may not be bound: the message for `on*` attributes.
    pub fn validate_attribute(self, name: &str) -> Option<String> {
        let event = event_of_handler(name)?;
        Some(format!(
            "Binding to event attribute '{name}' is disallowed for security reasons, \
             please use ({event})=..."
        ))
    }

    /// The names of all elements, in the order of the schema.
    pub fn all_known_element_names(self) -> Vec<&'static str> {
        REGISTRY.elements.iter().map(|(name, _)| &**name).collect()
    }

    /// The attributes of an element, in the order of the schema.
    ///
    /// Upstream wants to turn the properties to attributes, but the map it asks, `_PROP_TO_ATTR`,
    /// has the same direction as `_ATTR_TO_PROP`. So these are the names of the properties.
    pub fn all_known_attributes_of_element(self, tag_name: &str) -> Vec<&'static str> {
        let element = REGISTRY
            .type_of(&normalize_tag_name(tag_name, self.changes))
            .unwrap_or(REGISTRY.unknown);
        let mut names = REGISTRY.inherited(element, |element| &element.properties);
        for name in &mut names {
            *name = self.get_mapped_prop_name(name);
        }
        names
    }

    /// The events of an element, in the order of the schema.
    pub fn all_known_events_of_element(self, tag_name: &str) -> Vec<&'static str> {
        REGISTRY
            .type_of(&normalize_tag_name(tag_name, self.changes))
            .map_or_else(Vec::new, |element| REGISTRY.inherited(element, |element| &element.events))
    }

    /// Whether any element has an event of the name, ignoring case.
    pub fn is_known_event_of_any_element(self, event_name: &str) -> bool {
        // The schema stores event names in lowercase, but some events have camelCase names at
        // runtime (e.g. the vendor-prefixed `webkitAnimationEnd`), so compare ignoring case.
        REGISTRY.events.contains(&*to_lower_case(event_name))
    }
}

/// The event that an event handler such as `onclick` is for.
fn event_of_handler(name: &str) -> Option<&str> {
    let (prefix, event) = name.split_at_checked(2)?;
    prefix.eq_ignore_ascii_case("on").then_some(event)
}
