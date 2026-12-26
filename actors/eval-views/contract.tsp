namespace EvalViews;
alias Time = Int<0, 9007199254740991>;
alias Facts = List<Fact, 4096>;
model Command { nowMs: Time; facts: Facts; }
model Contract { command: Command; }

alias Flag = Bool;
alias Label = Text<512>;
alias Maybe = Nullable<Label>;
alias At = Nullable<Time>;
alias Value = Finite;
alias Point = Nullable<Value>;
alias Limits = List<Value, 2>;
alias Interval = Nullable<Limits>;
alias Signed = Int<-9007199254740991, 9007199254740991>;
alias Word = Int<0, 4294967295>;
model Seed { lo: Word; hi: Word; }
alias Bits = Int<0,64>;
model Bin { bits: Bits; count: Time; }
alias Histogram = List<Bin,65>;
model Unit { key: Time; numerator: Signed; denominator: Signed; bins?: Histogram; }
alias Units = List<Unit,4096>;
model Cell { units: Units; events: Time; missing: Time; seed?: Seed; }
alias MaybeCell = Nullable<Cell>;
model Total { cell: MaybeCell; excluded: Time; }
enum Statistic { ratio, proportion, mean_per_unit, quantile }
model Metric { id: Label; statistic: Statistic; min_units: Time; quantile?: Time; scale?: Time; }
model Summary {
  estimate: Point; ci: Interval; ci_method: Maybe; ci_unavailable: Maybe;
  n_units: Time; n_events: Time; excluded: Excluded;
}
model Excluded { no_session_identity: Time; measure_absent: Time; }
model Change { estimate: Point; ci: Interval; ci_unavailable: Maybe; }
model Budget { points: Time; exhausted: Labels; }
alias Labels = List<Label,4096>;
model Window { from_ms: Time; to_ms: Time; }
alias CompareTag = "compare";
model Compare { tag: CompareTag; metric: Metric; a: Total; b: Total; seed?: Seed; remaining: Time; }
model Comparison {
  schema: Label; a: Summary; b: Summary; difference: Change; relative: Change;
  shared_units: At; observational: Flag; budget: Budget;
}
model Compared { tag: CompareTag; value: Comparison; }

alias MetricTag = "metric";
model Bucket { at: Time; cell: MaybeCell; }
alias Buckets = List<Bucket,4096>;
model Group { value: Maybe; buckets: Buckets; }
alias Groups = List<Group,4096>;
model Days { baseline: Window; previous: Buckets; current: Buckets; }
model SeriesQuery {
  tag: MetricTag; metric: Metric; total: Total; remaining: Time;
  groups?: Groups; by: Flag; window: Window; step: Time; watermark: Time;
  distribution?: Label; control?: NullableDays;
}
alias NullableDays = Nullable<Days>;
model SeriesPoint { bucket_start_ms: Time; estimate: Point; ci: Interval; ci_unavailable: Maybe; n_units: Time; partial: Flag; }
alias Points = List<SeriesPoint,4096>;
model Series { stratum: Maybe; points: Points; }
alias Lines = List<Series,9>;
model Bar { lower: Value; upper: Value; count: Time; }
model Cumulative { upper: Value; p: Value; }
alias Bars = List<Bar,65>;
alias Ecdf = List<Cumulative,65>;
model Distribution { measure: Label; resolution: Label; buckets: Bars; ecdf: Ecdf; }
alias DistributionAnswer = Nullable<Distribution>;
model LimitPoint { bucket_start_ms: Time; value: Point; lcl: Point; ucl: Point; signal: Flag; }
alias ControlPoints = List<LimitPoint,4096>;
model Control { method: Label; baseline: Window; center: Value; points: ControlPoints; observational: Flag; }
alias ControlAnswer = Nullable<Control>;
model MetricBody {
  schema: Label; summary: Summary; series: Lines; distribution: DistributionAnswer;
  control: ControlAnswer; control_unavailable: Maybe; budget: Budget;
}
model Measured { tag: MetricTag; value: MetricBody; }

alias DrillTag = "drilldown";
enum Direction { lower_is_better, higher_is_better, neutral }
model Stratum { value: Maybe; cell: Cell; }
alias Strata = List<Stratum,4096>;
model Drill { tag: DrillTag; metric: Metric; strata: Strata; direction: Direction; remaining: Time; }
model Row {
  value: Maybe; estimate: Point; ci: Interval; ci_unavailable: Maybe; shrunk: Point;
  shrunk_unavailable: Maybe; n_units: Time; n_events: Time; excess_share: Point;
}
alias Rows = List<Row,4096>;
model Breakdown { schema: Label; rows: Rows; budget: Budget; }
model DrillAnswer { tag: DrillTag; value: Breakdown; }

alias OverviewTag = "overview";
model Score {
  metric: Metric; domain: Label; version: Time; role: Label; unit: Label; direction: Direction; lifecycle: Label;
  current: Total; previous: Total; seed?: Seed; updated: Times; sparkline?: Buckets;
}
alias Times = List<Time,4096>;
alias Scores = List<Score,512>;
model Overview {
  tag: OverviewTag; scores: Scores; previous: Window; remaining: Time;
  watermark: Time; emitted: Time; dropped: Time;
}
model Spark { bucket_start_ms: Time; estimate: Point; partial: Flag; }
alias Sparks = List<Spark,12>;
model Delta { previous: Window; estimate: Value; ci: Interval; ci_unavailable: Maybe; relative: Change; observational: Flag; }
alias MaybeDelta = Nullable<Delta>;
model Coverage { projector_lag_ms: At; capture_drop_rate: Point; capture_scope: Label; excluded_facts: Time; }
model ScoreRow {
  metric: Label; version: Time; role: Label; unit: Label; direction: Direction; lifecycle: Label;
  estimate: Point; ci: Interval; ci_method: Maybe; ci_unavailable: Maybe;
  n_units: Time; n_events: Time; excluded: Excluded; coverage: Coverage;
  delta: MaybeDelta; delta_unavailable: Maybe; sparkline?: Sparks;
}
alias ScoreRows = List<ScoreRow,512>;
model Domain { domain: Label; metrics: ScoreRows; }
alias Domains = List<Domain,512>;
model OverviewBody { schema: Label; domains: Domains; budget: Budget; }
model OverviewAnswer { tag: OverviewTag; value: OverviewBody; }

alias HealthTag = "health";
model Lane { lane: Label; family: Maybe; emitted: Signed; dropped: Signed; lag_ms: NullableLag; }
alias NullableLag = Nullable<Signed>;
alias Lanes = List<Lane,4096>;
model Projector { family: Label; updated_at_ms: Time; rows_projected: Time; last_error_code: Maybe; }
alias Projectors = List<Projector,4096>;
model Health { tag: HealthTag; lanes: Lanes; projectors: Projectors; emitted: Time; dropped: Time; oldest: At; }
model LaneSummary { lane: Label; family: Maybe; emitted: Time; dropped: Time; lag_ms_p95: Point; }
alias LaneSummaries = List<LaneSummary,4096>;
model Progress { family: Label; cursor_age_ms: Time; rows_projected: Time; last_error_code: Maybe; }
alias ProgressRows = List<Progress,4096>;
model Capture { emitted_total: Time; dropped_total: Time; emitted_24h: Time; dropped_24h: Time; }
model HealthBody { schema: Label; lanes_24h: LaneSummaries; projectors: ProgressRows; capture: Capture; oldest_unsent_age_ms: At; }
model HealthAnswer { tag: HealthTag; value: HealthBody; }
union Fact { Compare, SeriesQuery, Drill, Overview, Health }
union Answer { Compared, Measured, DrillAnswer, OverviewAnswer, HealthAnswer }
