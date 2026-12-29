# Configuration -------------------------------------------------------------

misc_dir <- "misc"
plot_files <- Sys.glob(file.path(misc_dir, "plot_*.bin"))

plot_colors <- c(
  "#4e79a7", "#f28e2b", "#e15759", "#76b7b2", "#59a14f",
  "#edc948", "#b07aa1", "#ff9da7", "#9c755f", "#bab0ac"
)
plot_colors_alpha20 <- paste0(plot_colors, "33")
plot_colors_alpha50 <- paste0(plot_colors, "80")

# use the same names the worker matched by acquisition and ejection
.PlotSampleNames <- function() {
  # a fresh unnamed cli run must never inherit names from an older gui export
  path <- if (file.exists("long.csv")) "long.csv" else "EchoMSkit_results.csv"
  if (!file.exists(path) || file.size(path) == 0) return(character())
  header <- names(read.csv(path, nrows = 0, check.names = FALSE))
  fields <- c("File", "well", "sample")
  if (!all(fields %in% header)) return(character())
  rows <- read.csv(path, colClasses = ifelse(header %in% fields, "character", "NULL"),
                   na.strings = NULL, check.names = FALSE)
  rows <- unique(rows[nzchar(rows$sample), ])
  setNames(rows$sample, paste(rows$File, rows$well, sep = "\r"))
}

sample_names <- .PlotSampleNames()

# Plot files ----------------------------------------------------------------

.PlotEchoMSkitFile <- function(plot_file) {
  acquisition <- sub("\\.bin$", "", sub("^plot_", "", basename(plot_file)))
  pdf_file <- basename(paste0(
    substr(plot_file, 1, nchar(plot_file) - 8),
    "pdf"
  ))

  # keep worklist text searchable using native fonts where available
  if (isTRUE(capabilities("aqua"))) {
    quartz(file = pdf_file, type = "pdf", width = 11.69, height = 8.27)
  } else if (isTRUE(capabilities("cairo"))) {
    cairo_pdf(pdf_file, width = 11.69, height = 8.27)
  } else {
    pdf(pdf_file, paper = "a4r", width = 0, height = 0, useDingbats = FALSE)
  }
  on.exit(dev.off(), add = TRUE)

  par(
    mfrow = c(5, 2),
    oma = c(0, 0, 0, 0),
    mar = c(2, 2.5, 1.8, 1.6)
  )

  print(pdf_file)

  plot_connection <- file(plot_file, "rb")
  on.exit(close(plot_connection), add = TRUE)

  n_compounds <- readBin(
    plot_connection,
    integer(),
    size = 2,
    signed = FALSE,
    endian = "little"
  )

  value_bytes <- 4L
  if (n_compounds == 0L) {
    version <- readBin(plot_connection, integer(), size = 2, endian = "little")
    if (version != 2L) stop("Unsupported plot version ", version)
    value_bytes <- 8L
    n_compounds <- readBin(plot_connection, integer(), size = 2, signed = FALSE, endian = "little")
  }

  for (compound_index in seq_len(n_compounds)) {
    color_index <- ((compound_index - 1) %% length(plot_colors_alpha50)) + 1

    compound_name <- readBin(plot_connection, character())
    xic_length <- readBin(
      plot_connection,
      integer(),
      size = 4,
      endian = "little"
    )
    xic_matrix <- matrix(
      readBin(
        plot_connection,
        numeric(),
        size = value_bytes,
        n = xic_length * 2,
        endian = "little"
      ),
      ncol = xic_length
    )
    rt_xic <- xic_matrix[1, ]
    intensity_xic <- xic_matrix[2, ]

    n_wells <- readBin(
      plot_connection,
      integer(),
      size = 2,
      signed = FALSE,
      endian = "little"
    )

    for (well_index in seq_len(n_wells)) {
      well_label <- readBin(plot_connection, character())
      sample_name <- sample_names[paste(acquisition, well_label, sep = "\r")]
      heading <- paste(compound_name, well_label)
      if (!is.na(sample_name)) heading <- paste(heading, sample_name, sep = "  |  ")
      rt_left <- readBin(
        plot_connection,
        integer(),
        size = 4,
        endian = "little"
      )
      rt_right <- readBin(
        plot_connection,
        integer(),
        size = 4,
        endian = "little"
      )

      rt_length <- (rt_xic[rt_right] - rt_xic[rt_left]) / 2
      rt_start <- rt_xic[rt_left] - rt_length
      rt_end <- rt_xic[rt_right] + rt_length

      plot_left <- max(1, findInterval(rt_start, rt_xic))
      plot_right <- findInterval(rt_end, rt_xic)
      visible <- plot_left:plot_right

      plot(
        x = rt_xic[visible],
        y = intensity_xic[visible],
        type = "n",
        main = heading,
        cex.main = min(1.1, 68 / nchar(heading, type = "width")),
        col.main = "#283942",
        xlab = "",
        ylab = "",
        ylim = c(0, max(1, intensity_xic[rt_left:rt_right])),
        yaxt = "n"
      )

      y_axis_ticks <- axTicks(2)
      axis(2, at = c(0, y_axis_ticks[length(y_axis_ticks) - 1]))

      rect(
        rt_xic[rt_left],
        par("usr")[3],
        rt_xic[rt_right],
        par("usr")[4],
        col = plot_colors_alpha20[color_index],
        border = NA
      )

      polygon(
        x = c(rt_xic[rt_left:rt_right], rt_xic[rt_right], rt_xic[rt_left]),
        y = c(intensity_xic[rt_left:rt_right], 0, 0),
        col = plot_colors_alpha50[color_index],
        border = NA
      )
      points(rt_xic[visible], intensity_xic[visible], pch = 16, cex = 1, col = "#1B2C37")
    }
  }

  return(invisible(pdf_file))
}


# Main ----------------------------------------------------------------------

pdf_files <- lapply(plot_files, .PlotEchoMSkitFile)
