request = function()
  local deadline = os.clock() + 0.010
  while os.clock() < deadline do end
  return wrk.format()
end
