use crate::{Job, Mode, Orientation};
use std::{io, path::Path};

fn quote(value: &str) -> io::Result<String> {
    if value.chars().any(char::is_control) {
        return Err(io::Error::other("名称或路径中包含控制字符"));
    }
    Ok(format!(
        "\"{}\"",
        value.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

// Each SCR statement occupies a single line. The model tab is made current
// before querying extents, even if the drawing was saved on a paper layout.
pub fn render(job: &Job, mode: Mode, marker: &Path) -> io::Result<String> {
    let device = quote(&job.printer.name)?;
    let marker = quote(&marker.to_string_lossy().replace('\\', "/"))?;
    let operation = match mode {
        Mode::Plot => {
            let paper = quote(&job.paper.local)?;
            let style = if job.mono { "monochrome.ctb" } else { "." };
            let orient = match job.orientation {
                Orientation::Auto => r#"(if (> _dx _dy) "_Landscape" "_Portrait")"#,
                Orientation::Landscape => r#""_Landscape""#,
                Orientation::Portrait => r#""_Portrait""#,
            };
            format!(
                r#"(command "._-plot" "_y" "" {device} {paper} "_Millimeters" {orient} "_No" "_Extents" "_Fit" "_Center" "_Yes" "{style}" "_Yes" "_As" "_No" "_No" "_Yes") (= 0 (logand 3 (getvar "CMDACTIVE")))"#
            )
        }
        Mode::ActiveX => {
            let paper = quote(&job.paper.canonical)?;
            let rotation = match job.orientation {
                Orientation::Auto => "(if (> _dx _dy) 1 0)",
                Orientation::Landscape => "1",
                Orientation::Portrait => "0",
            };
            let style = if job.mono { "monochrome.ctb" } else { "" };
            format!(
                r#"(vl-load-com) (setq doc (vla-get-ActiveDocument (vlax-get-acad-object)) lay (vla-get-ActiveLayout doc)) (vla-RefreshPlotDeviceInfo lay) (vla-put-ConfigName lay {device}) (vla-RefreshPlotDeviceInfo lay) (vla-put-CanonicalMediaName lay {paper}) (vla-put-PaperUnits lay 1) (vla-put-PlotRotation lay {rotation}) (vla-put-PlotType lay 1) (vla-put-UseStandardScale lay :vlax-true) (vla-put-StandardScale lay 0) (vla-put-CenterPlot lay :vlax-true) (vla-put-PlotWithPlotStyles lay :vlax-true) (vla-put-PlotWithLineweights lay :vlax-true) (vla-put-StyleSheet lay "{style}") (setq result (vl-catch-all-apply 'vla-PlotToDevice (list (vla-get-Plot doc) ""))) (and (not (vl-catch-all-error-p result)) (= result :vlax-true))"#
            )
        }
    };
    // Keep the layout setup separate so no long ActiveX command is truncated.
    Ok(format!(r#"(setq cb-vars '("FILEDIA" "CMDDIA" "ATTDIA" "BACKGROUNDPLOT" "FONTALT") cb-old (mapcar 'getvar cb-vars))
(defun cb-restore () (mapcar 'setvar cb-vars cb-old))
(defun cb-report (s / f) (if (setq f (open {marker} "w")) (progn (write-line s f) (close f))))
(defun cb-output (/ doc lay result) {operation})
(defun cb-print (/ _lo _hi _dx _dy) (mapcar 'setvar cb-vars '(0 0 0 0 "simplex.shx")) (setvar "TILEMODE" 1) (command "._zoom" "_Extents") (setq _lo (getvar "EXTMIN") _hi (getvar "EXTMAX") _dx (- (car _hi) (car _lo)) _dy (- (cadr _hi) (cadr _lo))) (cb-output))
(defun cb-run (/ *error*) (defun *error* (msg) (cb-restore) (cb-report "FAIL") (princ msg)) (setq cb-ok (cb-print)) (cb-restore) (cb-report (if cb-ok "OK" "FAIL")))
(cb-run)
(command "._quit" "_y")
"#).replace('\n',"\r\n"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escapes() {
        assert_eq!(quote(r#"\\srv\A"B"#).unwrap(), r#""\\\\srv\\A\"B""#);
        assert!(quote("a\nb").is_err());
    }
}
