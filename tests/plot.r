# exercise the plot script without touching any project files
check_plot_names <- function() {
  script <- normalizePath("EchoMSkit_plot.r", mustWork = TRUE)
  folder <- tempfile("echomskit-plots-")
  stopifnot(dir.create(folder))
  old <- setwd(folder)
  on.exit({
    setwd(old)
    unlink(folder, recursive = TRUE)
  })
  source(script, local = TRUE)
  stopifnot(length(sample_names) == 0L)

  header <- "sample,ID,well,Sample_ID,area,height,File"
  writeLines(c(header, "old,x,1 L1,old,1,1,run.wiff"), "EchoMSkit_results.csv")
  stopifnot(identical(unname(.PlotSampleNames()), "old"))
  writeLines(c("sample,ID,well,area,height", "run.wiff,x,1 L1,0,0"), "long.csv")
  stopifnot(length(.PlotSampleNames()) == 0L)

  # repeated wells, multiple transitions and names that look like missing values
  writeLines(c(
    header, '"First, named",x,1 L1,id,0,0,run.wiff',
    '"First, named",y,1 L1,id,0,0,run.wiff', "NA,x,2 L1,id,0,0,run.wiff",
    "0007,x,1 L1,id,0,0,other.wiff", ",x,3 L1,,0,0,run.wiff"
  ), "long.csv")
  names <- .PlotSampleNames()
  stopifnot(
    length(names) == 3L, names[["run.wiff\r1 L1"]] == "First, named",
    names[["run.wiff\r2 L1"]] == "NA", names[["other.wiff\r1 L1"]] == "0007"
  )
}

check_plot_names()
